// THE ORACLE FOR THE AUDIT EXPORT MIGRATION.
//
// `audit-export.ts`'s CSV assembly, JSONL ordering and both filename spellings now come from
// wasm (`audit_csv_*` / `audit_jsonl_*` in device/console-logic). This file keeps the
// pre-migration TypeScript verbatim as the oracle and asserts the migrated functions answer
// exactly the same over a matrix. What stays at the seam on both sides is only the platform
// work neither version decides: `Date` readings (the CSV timestamps, the JSONL name's UTC
// components), `JSON.stringify`'s per-line texts, and the name resolver callbacks — the
// oracle resolves them in the row builder, the migrated code pre-resolves them per line.
import { describe, expect, it } from "vitest";
import type { AuditLine } from "./api";
import {
  auditCsv,
  auditCsvName,
  auditJsonl,
  auditJsonlName,
  type AuditName
} from "./audit-export";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleAuditCsv(lines: AuditLine[], deviceName: AuditName, tokenName: AuditName): string {
  const rows = [
    ["timestamp", "kind", "device", "device_id", "token", "token_id", "tool", "status", "detail"],
    ...lines.map((line) => [
      new Date(line.ts_ms).toISOString(),
      line.kind,
      deviceName(line.device_id),
      line.device_id ?? "",
      tokenName(line.token_id),
      line.token_id ?? "",
      line.tool ?? "",
      String(line.status),
      line.detail ?? ""
    ])
  ];
  const cell = (value: string) => '"' + value.replace(/"/g, '""') + '"';
  return rows.map((row) => row.map(cell).join(",")).join("\r\n") + "\r\n";
}

function oracleAuditCsvName(at: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  return (
    "summrise-audit-" +
    String(at.getFullYear()) +
    pad(at.getMonth() + 1) +
    pad(at.getDate()) +
    "-" +
    pad(at.getHours()) +
    pad(at.getMinutes()) +
    pad(at.getSeconds()) +
    ".csv"
  );
}

function oracleCompactIso(ms: number): string {
  const at = new Date(ms);
  const pad = (value: number, width = 2) => String(value).padStart(width, "0");
  return (
    String(at.getUTCFullYear()) +
    pad(at.getUTCMonth() + 1) +
    pad(at.getUTCDate()) +
    "T" +
    pad(at.getUTCHours()) +
    pad(at.getUTCMinutes()) +
    pad(at.getUTCSeconds()) +
    "." +
    pad(at.getUTCMilliseconds(), 3) +
    "Z"
  );
}

function oracleAuditJsonl(lines: AuditLine[]): string {
  if (lines.length === 0) return "";
  return (
    lines
      .slice()
      .sort((left, right) => left.ts_ms - right.ts_ms)
      .map((line) => JSON.stringify(line))
      .join("\n") + "\n"
  );
}

function oracleAuditJsonlName(lines: AuditLine[]): string {
  if (lines.length === 0) return "summrise-audit-empty.ndjson";
  const moments = lines.map((line) => line.ts_ms);
  const from = Math.min(...moments);
  const to = Math.max(...moments) + 1;
  return `summrise-audit-${oracleCompactIso(from)}_to_${oracleCompactIso(to)}.ndjson`;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const baseLine: AuditLine = {
  ts_ms: Date.UTC(2026, 10, 2, 11, 30, 0),
  kind: "mcp",
  device_id: "device-1",
  token_id: "token-1",
  tool: "runs.exec",
  detail: 'run "a,b" exited 0',
  status: 200
};

const byId: AuditName = (id) => (id ? `named:${id}` : "");
const emptyNames: AuditName = () => "";
const fancyNames: AuditName = (id) => (id === null || id === undefined ? "" : 'x,"y"\n😀');

const resolverPairs: { device: AuditName; token: AuditName }[] = [
  { device: () => "workshop", token: () => "operator" },
  { device: emptyNames, token: emptyNames },
  { device: byId, token: byId },
  { device: fancyNames, token: fancyNames }
];

const csvLineSets: AuditLine[][] = [
  [],
  [baseLine],
  [{ ...baseLine, device_id: null, token_id: null }],
  [{ ...baseLine, device_id: undefined, token_id: undefined, tool: undefined, detail: undefined }],
  [{ ...baseLine, detail: "comma, quote \" and\nnewline\r\ninside" }],
  [{ ...baseLine, detail: "unicode 😀 ünïcödé — dash", tool: "tööls.😀" }],
  [{ ...baseLine, status: 0 }, { ...baseLine, status: 404 }, { ...baseLine, status: -1 }],
  [{ ...baseLine, kind: "" }, { ...baseLine, detail: "" }],
  [baseLine, { ...baseLine, ts_ms: Date.UTC(2026, 10, 2, 11, 31, 5), detail: "second" }]
];

const csvDates: Date[] = [
  new Date(2026, 10, 2, 9, 5, 7),
  new Date(2026, 0, 1, 0, 0, 0),
  new Date(999, 0, 1, 2, 3, 4),
  new Date(2030, 11, 31, 23, 59, 59)
];

function jsonlLine(tool: string, tsMs: number, extra: Partial<AuditLine> = {}): AuditLine {
  return { ...baseLine, tool, ts_ms: tsMs, ...extra };
}

const jsonlSets: AuditLine[][] = [
  [],
  [jsonlLine("only", 1000)],
  [jsonlLine("late", 3000), jsonlLine("early", 1000), jsonlLine("middle", 2000)],
  // Equal moments keep the given order.
  [jsonlLine("first", 1000), jsonlLine("second", 1000), jsonlLine("third", 1000)],
  [jsonlLine("b", 2000), jsonlLine("a", 1000), jsonlLine("b2", 2000), jsonlLine("a2", 1000)],
  [jsonlLine("uni", 1000, { detail: "😀 ünïcödé" })],
  [jsonlLine("neg", -5000), jsonlLine("zero", 0), jsonlLine("pos", 5000)]
];

const jsonlNameSets: AuditLine[][] = [
  [],
  [jsonlLine("only", Date.UTC(2026, 10, 2, 11, 30, 0))],
  [jsonlLine("late", Date.UTC(2026, 10, 2, 11, 30, 2)), jsonlLine("early", Date.UTC(2026, 10, 2, 11, 30, 0)), jsonlLine("middle", Date.UTC(2026, 10, 2, 11, 30, 1))],
  // The +1ms end rolls the second, and the year, over.
  [jsonlLine("edge", Date.UTC(2026, 10, 2, 11, 30, 0, 999))],
  [jsonlLine("year-end", Date.UTC(2026, 11, 31, 23, 59, 59, 999))],
  [jsonlLine("same", 4242), jsonlLine("same-again", 4242)],
  [jsonlLine("nan", Number.NaN)]
];

describe("the wasm audit export decisions match the pre-migration TypeScript", () => {
  it.each(
    csvLineSets.flatMap((lines, lineIndex) =>
      resolverPairs.map((resolvers, resolverIndex) => [lineIndex, resolverIndex, lines, resolvers] as const)
    )
  )("auditCsv case %s resolvers %s", (_l, _r, lines, resolvers) => {
    expect(auditCsv(lines, resolvers.device, resolvers.token)).toBe(
      oracleAuditCsv(lines, resolvers.device, resolvers.token)
    );
  });

  it("auditCsv throws on an invalid moment, as the oracle does", () => {
    const lines = [{ ...baseLine, ts_ms: Number.NaN }];
    expect(() => auditCsv(lines, emptyNames, emptyNames)).toThrow(RangeError);
    expect(() => oracleAuditCsv(lines, emptyNames, emptyNames)).toThrow(RangeError);
  });

  it.each(csvDates.map((date, index) => [index, date] as const))("auditCsvName case %s", (_index, date) => {
    expect(auditCsvName(date)).toBe(oracleAuditCsvName(date));
  });

  it.each(jsonlSets.map((lines, index) => [index, lines] as const))("auditJsonl case %s", (_index, lines) => {
    expect(auditJsonl(lines)).toBe(oracleAuditJsonl(lines));
  });

  it.each(jsonlNameSets.map((lines, index) => [index, lines] as const))("auditJsonlName case %s", (_index, lines) => {
    expect(auditJsonlName(lines)).toBe(oracleAuditJsonlName(lines));
  });
});
