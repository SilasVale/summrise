// THE ORACLE FOR THE API QUERY MIGRATION.
//
// Route paths are now built by wasm (`api_encode_component` / `api_query_json` in
// device/console-logic). This file compares them against the real JS built-ins and against the
// pre-migration template expressions, transcribed verbatim. A lone surrogate is a typed edge, not
// a case here: JS `encodeURIComponent` throws `URIError`, while the string crosses to Rust as
// UTF-8 (wasm-bindgen's TextEncoder replaces it with U+FFFD), so the throw has no mirror.
import { describe, expect, it } from "vitest";
import { apiEncodeComponent, apiQuery } from "./logic";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const oracleAudit = (limit: number, device?: string) =>
  `?limit=${limit}${device ? `&device=${encodeURIComponent(device)}` : ""}`;

const oracleAuditRange = (range: { from: number; to: number }, device: string | undefined, limit: number) =>
  `?from=${Math.trunc(range.from)}&to=${Math.trunc(range.to)}&limit=${limit}` +
  `${device ? `&device=${encodeURIComponent(device)}` : ""}`;

const oracleAuditExport = (range: { from: number; to: number }, device?: string) =>
  `?from=${Math.trunc(range.from)}&to=${Math.trunc(range.to)}` +
  `${device ? `&device=${encodeURIComponent(device)}` : ""}`;

const oracleAuditDay = (device?: string) =>
  device ? `?device=${encodeURIComponent(device)}` : "";

const oracleAuditJoin = (device: string, traces: readonly string[]) =>
  `?device=${encodeURIComponent(device)}` +
  `&traces=${traces.map((trace) => encodeURIComponent(trace)).join(",")}`;

const oracleJournalDay = (device: string, from: number, to: number) =>
  `?device=${encodeURIComponent(device)}&from=${Math.trunc(from)}&to=${Math.trunc(to)}`;

const oracleJournalRead = (device: string, options: { before?: number; limit?: number }) =>
  `?device=${encodeURIComponent(device)}` +
  (options.limit === undefined ? "" : `&limit=${options.limit}`) +
  (options.before === undefined ? "" : `&before=${options.before}`);

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

const names = ["", "plain", "dev one", "a/b?c=d&e", "中文", "😀", "a+b,c;d", "\u{FEFF}"];

describe("the wasm api query building matches the pre-migration TypeScript", () => {
  it.each(names)("encodeURIComponent(%j)", (value) => {
    expect(apiEncodeComponent(value)).toBe(encodeURIComponent(value));
  });

  it.each([
    [20, undefined],
    [20, "dev one"],
    [0, "中文/😀"],
    [20.5, "a b"]
  ])("audit(%s, %j)", (limit, device) => {
    expect(apiQuery([["limit", String(limit)], ["device", device ?? null]]))
      .toBe(oracleAudit(limit, device));
  });

  it.each([
    [{ from: 1.9, to: -0.5 }, undefined, 1000],
    [{ from: 0, to: 1e21 }, "dev one", 20],
    [{ from: -1e21, to: 0 }, "中文", 0]
  ])("auditRange(%j, %j, %s)", (range, device, limit) => {
    expect(apiQuery([
      ["from", range.from],
      ["to", range.to],
      ["limit", String(limit)],
      ["device", device ?? null]
    ])).toBe(oracleAuditRange(range, device, limit));
  });

  it.each([
    [{ from: 1.9, to: 2 }, undefined],
    [{ from: 0, to: 1e21 }, "dev one"]
  ])("auditExport(%j, %j)", (range, device) => {
    expect(apiQuery([["from", range.from], ["to", range.to], ["device", device ?? null]]))
      .toBe(oracleAuditExport(range, device));
  });

  it.each([undefined, "dev one", "中文/😀"])("auditDay(%j)", (device) => {
    expect(apiQuery([["device", device ?? null]])).toBe(oracleAuditDay(device));
  });

  it.each([
    ["dev one", []],
    ["dev-1", ["a b", "c/d"]],
    ["中文", ["trace-1"]]
  ])("auditJoin(%j, %j)", (device, traces) => {
    expect(apiQuery([["device", device], ["traces", traces]]))
      .toBe(oracleAuditJoin(device, traces));
  });

  it.each([
    ["dev one", 1.9, -0.5],
    ["dev-1", 0, 1e21]
  ])("journalDay(%j, %s, %s)", (device, from, to) => {
    expect(apiQuery([["device", device], ["from", from], ["to", to]]))
      .toBe(oracleJournalDay(device, from, to));
  });

  it.each([
    ["dev one", {}],
    ["dev-1", { limit: 0 }],
    ["dev-1", { before: 5, limit: 10 }],
    ["中文", { before: 0 }]
  ] as Array<[string, { before?: number; limit?: number }]>)("journalRead(%j, %j)", (device, options) => {
    expect(apiQuery([
      ["device", device],
      ["limit", options.limit === undefined ? null : String(options.limit)],
      ["before", options.before === undefined ? null : String(options.before)]
    ])).toBe(oracleJournalRead(device, options));
  });
});
