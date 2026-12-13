// THE ORACLE FOR THE OPS VIRTUALIZATION MIGRATION (SECOND CUT).
//
// `opsMerge.ts`'s fixed- and variable-height windowing now comes from wasm (`ops_virtual_*`
// in device/console-logic). This file keeps the pre-migration TypeScript verbatim as the
// oracle and asserts the migrated functions answer exactly the same over a matrix. Only the
// bounds cross the seam (the session-spine precedent): the shell slices its own row objects
// with the returned bounds, so row identity survives — pinned by the `toBe` assertion below,
// which the JSON round-trip would have broken. Height estimates reuse the first cut's wasm.
import { describe, expect, it } from "vitest";
import {
  virtualizeOpsRows,
  virtualizeOpsRowsByHeights,
  type OpsRow,
  type OpsRowHeights,
  type OpsVirtualWindow
} from "./opsMerge";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleEstimateOpsRowHeight(row: OpsRow): number {
  if (row.kind === "step") return 96;
  return row.level === 0 ? 30 : 24;
}

function oracleVirtualizeOpsRows(
  rows: readonly OpsRow[],
  scrollTop: number,
  viewportHeight: number,
  rowHeight = 28,
  overscan = 6
): OpsVirtualWindow {
  const safeRow = rowHeight > 0 ? rowHeight : 28;
  const top = Math.max(0, scrollTop);
  const start = Math.max(0, Math.floor(top / safeRow) - overscan);
  const visible = Math.ceil(Math.max(0, viewportHeight) / safeRow) + overscan * 2;
  const end = Math.min(rows.length, start + visible);
  return { start, end, total: rows.length, rows: rows.slice(start, end) };
}

function oracleVirtualizeOpsRowsByHeights(
  rows: readonly OpsRow[],
  scrollTop: number,
  viewportHeight: number,
  heights: OpsRowHeights,
  overscanPx = 240
): OpsVirtualWindow {
  const offsets: number[] = [0];
  for (let i = 0; i < rows.length; i += 1) {
    const measured = heights[rows[i].key];
    const height = measured && measured > 0 ? measured : oracleEstimateOpsRowHeight(rows[i]);
    offsets.push(offsets[i] + height);
  }
  const total = offsets[rows.length] ?? 0;
  const top = Math.max(0, scrollTop - overscanPx);
  const bottom = Math.min(total, scrollTop + Math.max(0, viewportHeight) + overscanPx);
  let start = 0;
  while (start < rows.length && offsets[start + 1] <= top) start += 1;
  let end = start;
  while (end < rows.length && offsets[end] < bottom) end += 1;
  return {
    start,
    end,
    total: rows.length,
    rows: rows.slice(start, end),
    topPx: offsets[start],
    bottomPx: Math.max(0, total - offsets[end])
  };
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const callRow = (key: string): OpsRow => ({ key, level: 2, kind: "call", label: key });
const rows = (count: number): OpsRow[] => Array.from({ length: count }, (_, i) => callRow(`r${i}`));

const fixedCases: { rows: OpsRow[]; scrollTop: number; viewportHeight: number; rowHeight?: number; overscan?: number }[] = [
  { rows: [], scrollTop: 100, viewportHeight: 100 },
  { rows: rows(1), scrollTop: 0, viewportHeight: 100 },
  { rows: rows(100), scrollTop: 280, viewportHeight: 112, rowHeight: 28, overscan: 2 },
  { rows: rows(100), scrollTop: 0, viewportHeight: 0, overscan: 6 },
  { rows: rows(100), scrollTop: -50, viewportHeight: 112, rowHeight: 28, overscan: 2 },
  { rows: rows(100), scrollTop: 1_000_000, viewportHeight: 112, rowHeight: 28, overscan: 2 },
  { rows: rows(20), scrollTop: 280, viewportHeight: 112, rowHeight: 0, overscan: 2 },
  { rows: rows(20), scrollTop: 280, viewportHeight: 112, rowHeight: -5, overscan: 2 },
  { rows: rows(20), scrollTop: 280, viewportHeight: -10, rowHeight: 28, overscan: 2 },
  { rows: rows(20), scrollTop: 100.7, viewportHeight: 100.3, rowHeight: 28.5, overscan: 1.5 },
  { rows: rows(10), scrollTop: 56, viewportHeight: 28, rowHeight: 28, overscan: 0 }
];

const stepRow = (key: string): OpsRow => ({ key, level: 3, kind: "step", label: key });
const eightRows: OpsRow[] = Array.from({ length: 8 }, (_, i) => callRow(`r${i}`));
const uniformHeights: OpsRowHeights = Object.fromEntries(eightRows.map((row) => [row.key, 28]));

const heightsCases: {
  rows: OpsRow[];
  scrollTop: number;
  viewportHeight: number;
  heights: OpsRowHeights;
  overscanPx?: number;
}[] = [
  { rows: [], scrollTop: 100, viewportHeight: 100, heights: {} },
  { rows: rows(1), scrollTop: 0, viewportHeight: 100, heights: {} },
  { rows: eightRows, scrollTop: 200, viewportHeight: 80, heights: uniformHeights, overscanPx: 40 },
  {
    rows: eightRows,
    scrollTop: 200,
    viewportHeight: 80,
    heights: { ...uniformHeights, r0: 220 },
    overscanPx: 40
  },
  {
    rows: eightRows,
    scrollTop: 280,
    viewportHeight: 60,
    heights: { ...uniformHeights, r2: 96 },
    overscanPx: 40
  },
  // No measurements at all: every row takes its estimate (step 96, header 30, call 24).
  {
    rows: [
      { key: "s", level: 0, kind: "session", label: "s" },
      callRow("c"),
      stepRow("e")
    ],
    scrollTop: 0,
    viewportHeight: 10_000,
    heights: {},
    overscanPx: 0
  },
  // Zero, negative and NaN measurements all fall back to the estimate.
  {
    rows: eightRows,
    scrollTop: 100,
    viewportHeight: 200,
    heights: { r0: 0, r1: -5, r2: Number.NaN, r3: 50 },
    overscanPx: 10
  },
  { rows: eightRows, scrollTop: 100_000, viewportHeight: 80, heights: uniformHeights, overscanPx: 40 },
  { rows: eightRows, scrollTop: -100, viewportHeight: 80, heights: uniformHeights, overscanPx: 40 },
  { rows: eightRows, scrollTop: 100, viewportHeight: 80, heights: uniformHeights, overscanPx: -50 },
  { rows: eightRows, scrollTop: 0, viewportHeight: 0, heights: uniformHeights }
];

describe("the wasm ops virtual windows match the pre-migration TypeScript", () => {
  it.each(fixedCases.map((scenario, index) => [index, scenario] as const))("virtualizeOpsRows case %s", (_index, scenario) => {
    expect(
      virtualizeOpsRows(scenario.rows, scenario.scrollTop, scenario.viewportHeight, scenario.rowHeight, scenario.overscan)
    ).toEqual(
      oracleVirtualizeOpsRows(scenario.rows, scenario.scrollTop, scenario.viewportHeight, scenario.rowHeight, scenario.overscan)
    );
  });

  it.each(heightsCases.map((scenario, index) => [index, scenario] as const))(
    "virtualizeOpsRowsByHeights case %s",
    (_index, scenario) => {
      expect(
        virtualizeOpsRowsByHeights(scenario.rows, scenario.scrollTop, scenario.viewportHeight, scenario.heights, scenario.overscanPx)
      ).toEqual(
        oracleVirtualizeOpsRowsByHeights(scenario.rows, scenario.scrollTop, scenario.viewportHeight, scenario.heights, scenario.overscanPx)
      );
    }
  );

  it("hands back the caller's own row objects, sliced at the returned bounds", () => {
    const fleet = rows(100);
    const fixed = virtualizeOpsRows(fleet, 280, 112, 28, 2);
    expect(fixed.rows[0]).toBe(fleet[fixed.start]);
    const byHeights = virtualizeOpsRowsByHeights(eightRows, 200, 80, uniformHeights, 40);
    expect(byHeights.rows[0]).toBe(eightRows[byHeights.start]);
    // Spacer conservation: above + mounted + below is the fleet's total height.
    const mounted = byHeights.rows.reduce((sum, row) => sum + (uniformHeights[row.key] ?? 0), 0);
    expect((byHeights.topPx ?? 0) + mounted + (byHeights.bottomPx ?? 0)).toBe(8 * 28);
  });
});
