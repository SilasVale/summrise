// THE ORACLE FOR THE API ANSWER MIGRATION.
//
// `api.ts`'s answer classification now comes from wasm (`api_*` in device/console-logic). This file
// keeps the pre-migration TypeScript verbatim as the oracle and asserts the migrated seam answers
// exactly the same over a matrix of (status, ok, statusText, body) shapes. The oracle is a copy on
// purpose: it must not import the code it judges, and it outlives the deleted originals.
import { describe, expect, it } from "vitest";
import {
  apiAuditDayGuard,
  apiAuditExportError,
  apiAuditExportFilename,
  apiCallDecision,
  type ApiCallDecision
} from "./logic";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

/** The old `NoAnswer` constructor's message. */
function oracleNoAnswerMessage(status: number, reason?: string): string {
  return reason ?? (status > 0
    ? `the edge answered this read with a web page, not the console (HTTP ${status})`
    : "the edge answered this read with a web page, not the console");
}

/** The old inline body of `call<T>` after `fetch`, with the error objects flattened to their fields. */
function oracleCallDecision(status: number, ok: boolean, statusText: string, text: string): ApiCallDecision {
  let body: any;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    return { kind: "no_answer", message: oracleNoAnswerMessage(status) };
  }
  if (!ok) {
    const failure = body as { error?: string; message?: string } | null;
    const code = failure?.error ?? statusText;
    return { kind: "http_error", status, code, message: failure?.message ?? null };
  }
  return { kind: "ok" };
}

/** The old `/audit/day` guard over the object `call` parsed. */
function oracleAuditDayGuard(dayJson: string): { ok: boolean; reason: string | null } {
  const day = JSON.parse(dayJson);
  if (day === null || typeof day !== "object" || typeof day.client_calls !== "number") {
    return { ok: false, reason: "the day's answer carried no counts" };
  }
  return { ok: true, reason: null };
}

/** The old `/audit/export` refusal split. */
function oracleAuditExportError(statusText: string, body: string): { code: unknown; message: unknown } {
  let code: unknown = statusText;
  let message: unknown = null;
  try {
    const failure = JSON.parse(body) as { error?: string; message?: string };
    code = failure.error ?? code;
    message = failure.message ?? null;
  } catch {
    // A proxy's non-JSON refusal keeps the status text as its code.
  }
  return { code, message };
}

/** The old `Content-Disposition` filename read. */
function oracleAuditExportFilename(disposition: string): string {
  return /filename="([^"]+)"/.exec(disposition)?.[1] ?? "summrise-audit.ndjson";
}

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

describe("the wasm api decisions match the pre-migration TypeScript", () => {
  it.each([
    [200, true, "OK", '{"a":1}'],
    [200, true, "OK", ""],
    [200, true, "OK", "null"],
    [204, true, "No Content", ""],
    [200, true, "OK", "<html>"],
    [401, false, "Unauthorized", "<!doctype html>"],
    [0, false, "", "<html>"],
    [500, false, "Internal Server Error", "null"],
    [403, false, "Forbidden", '{"error":"grant_expired","message":"ask the owner"}'],
    [400, false, "Bad Request", '{"error":null}'],
    [400, false, "Bad Request", '{"error":5,"message":0}'],
    [503, false, "Service Unavailable", '{"error":{"nested":true}}'],
    [502, false, "Bad Gateway", "[1,2]"],
    [404, false, "Not Found", '"string"'],
    [404, false, "Not Found", "5"],
    [404, false, "Not Found", "{}"],
    [401, false, "Unauthorized", '{"error":"","message":""}'],
    [502, false, "Bad Gateway", " "],
    [400, false, "Bad Request", "0"]
  ])("call(%s, %s, %j, %j)", (status, ok, statusText, text) => {
    const actual = apiCallDecision(status, ok, statusText, text);
    const expected = oracleCallDecision(status, ok, statusText, text);
    // A null message and an absent one are the same to HttpError (`??`); normalize the oracle's.
    expect({ ...actual, message: (actual as { message?: unknown }).message ?? null })
      .toEqual({ ...expected, message: (expected as { message?: unknown }).message ?? null });
  });

  it.each([
    '{"client_calls":0}',
    '{"client_calls":12}',
    '{"client_calls":"12"}',
    '{"client_calls":null}',
    '{"client_calls":{}}',
    '{"client_calls":true}',
    "null",
    "[]",
    '"x"',
    "5",
    "{}"
  ])("auditDay guard(%s)", (dayJson) => {
    expect(apiAuditDayGuard(dayJson)).toEqual(oracleAuditDayGuard(dayJson));
  });

  it.each([
    '{"error":"too_big","message":"the window is too large"}',
    "<html>",
    "null",
    "[1,2]",
    '{"error":null}',
    '{"error":"x","message":null}',
    '{"error":5,"message":false}',
    '"string"',
    ""
  ])("auditExport error(%j)", (body) => {
    expect(apiAuditExportError("Payload Too Large", body)).toEqual(oracleAuditExportError("Payload Too Large", body));
  });

  it.each([
    'attachment; filename="summrise-audit-2026-12-01.ndjson"',
    "",
    "attachment",
    'filename=""',
    'filename=""; filename="second.ndjson"',
    'filename="unterminated',
    'xfilename="inside.ndjson"',
    'filename="first.ndjson"; filename="second.ndjson"',
    'filename="a\\"b"'
  ])("auditExport filename(%j)", (disposition) => {
    expect(apiAuditExportFilename(disposition)).toBe(oracleAuditExportFilename(disposition));
  });
});
