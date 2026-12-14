// THE ORACLE FOR THE TERMINAL TABS MIGRATION.
//
// `terminalTabs.ts`'s label branch, rename-field ruling and rename landing now come from
// wasm (`terminal_*` in device/console-logic). This file keeps the pre-migration TypeScript
// verbatim as the oracle and asserts the migrated functions answer exactly the same over a
// matrix. Two seam facts stay on both sides: the age spelling is the format family's (computed
// from the page clock here, handed over there), and rename match flags are applied to the
// shell's own tab objects — so untouched tabs keep their identity, pinned below with `toBe`.
import { describe, expect, it } from "vitest";
import { compactAge } from "./age";
import { renameTab, tabLabel, titleFromInput, type Tab } from "./terminalTabs";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleTabLabel(tab: Tab, nowMs: number): string {
  if (tab.title !== null) return tab.title;
  if (typeof tab.startedAtMs !== "number") return tab.kind;
  return `${tab.kind} · ${compactAge(nowMs - tab.startedAtMs)}`;
}

function oracleTitleFromInput(value: string): string | null {
  const collapsed = value.trim().replace(/\s+/g, " ");
  if (!collapsed) return null;
  return Array.from(collapsed).slice(0, 60).join("");
}

function oracleRenameTab(tabs: readonly Tab[], key: string, title: string | null): Tab[] {
  if (!tabs.some((tab) => tab.key === key)) return [...tabs];
  return tabs.map((tab) => (tab.key === key ? { ...tab, title } : tab));
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const NOW = Date.UTC(2026, 10, 5, 12, 0, 0);
const MINUTE = 60_000;

function tab(key: string, kind: string, title: string | null, startedAtMs?: number): Tab {
  return { key, session: key, kind, title, startedAtMs };
}

const labelCases: { tab: Tab; nowMs: number }[] = [
  { tab: tab("a", "pty", "prod db", NOW - 12 * MINUTE), nowMs: NOW },
  { tab: tab("a", "pty", "", NOW - 12 * MINUTE), nowMs: NOW },
  { tab: tab("a", "pty", null, NOW - 12 * MINUTE), nowMs: NOW },
  { tab: tab("a", "ssh", null, NOW - 2 * 60 * MINUTE), nowMs: NOW },
  { tab: tab("a", "pty", null), nowMs: NOW },
  { tab: tab("a", "pty", null, Number.NaN), nowMs: NOW },
  { tab: tab("a", "pty", null, NOW + MINUTE), nowMs: NOW }
];

const titleCases: string[] = [
  "",
  "   ",
  "  prod   db  ",
  "\t a\u00a0\u3000b\nc\ufeffd ",
  "\ufefflead and trail\ufeff",
  "a\u0085b",
  "x".repeat(70),
  "😀".repeat(40),
  "😀".repeat(70),
  `${"y".repeat(59)} tail`,
  `${"y".repeat(59)}😀z`
];

describe("the wasm terminal tab decisions match the pre-migration TypeScript", () => {
  it.each(labelCases.map((scenario, index) => [index, scenario] as const))("tabLabel case %s", (_index, scenario) => {
    expect(tabLabel(scenario.tab, scenario.nowMs)).toBe(oracleTabLabel(scenario.tab, scenario.nowMs));
  });

  it.each(titleCases.map((value, index) => [index, value] as const))("titleFromInput case %s", (_index, value) => {
    expect(titleFromInput(value)).toBe(oracleTitleFromInput(value));
  });

  it("renameTab replaces only the named tab and keeps the others identical", () => {
    const first = tab("a", "pty", null, NOW);
    const second = tab("b", "ssh", "staging", NOW);
    const fleet = [first, second];
    const renamed = renameTab(fleet, "a", "prod db");
    expect(renamed).toEqual(oracleRenameTab(fleet, "a", "prod db"));
    expect(renamed[0]).not.toBe(first);
    expect(renamed[1]).toBe(second);
    expect(renamed).not.toBe(fleet);
  });

  it("renameTab clears a title and copies the list when the key is absent", () => {
    const named = tab("a", "pty", "prod db", NOW);
    expect(renameTab([named], "a", null)).toEqual(oracleRenameTab([named], "a", null));
    const fleet = [named];
    const untouched = renameTab(fleet, "missing", "prod db");
    expect(untouched).toEqual(fleet);
    expect(untouched).not.toBe(fleet);
    expect(untouched[0]).toBe(named);
    expect(renameTab([], "a", "x")).toEqual(oracleRenameTab([], "a", "x"));
  });

  it("renameTab lands on every tab carrying the key", () => {
    const fleet = [tab("a", "pty", null), tab("b", "ssh", null), tab("a", "serial", "old")];
    const renamed = renameTab(fleet, "a", "");
    expect(renamed).toEqual(oracleRenameTab(fleet, "a", ""));
    expect(renamed[1]).toBe(fleet[1]);
  });
});
