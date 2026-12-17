// THE CONSOLE'S TOOL VOCABULARY, PINNED — the hundred-and-forty-first list's other half.
//
// **THE AGENT AND THIS PAGE AGREE BY SPELLING, AND NOTHING CHECKED IT.** `callTool(grant, "terminal.read", …)` travels to the
// device's MCP surface, which resolves the name against its own `ToolDef` table with an EXACT lookup — a name that is not
// there is not a compile error anywhere; it is a failed call in the UI, in production, on a device. The panel has carried a
// gate for exactly this since 2026-10-15 (`agent/tests/panel_tool_names.rs`: *"the panel and the agent are two processes that
// agree by spelling"*). The console had none, and this file is it — in inventory form.
//
// WHY INVENTORY AND NOT A DIRECT COMPARISON. Measured 2026-11-12 against a LIVE DEVICE (`GET /fleet/<id>/tools` on
// DESKTOP-9VH92BJ, 0.3.292): 46 tools, EVERY ONE namespaced with a dot — `terminal.read`, `files.read`, `plugins.list`,
// `system.process_list` — and this page's list matches 31 of them exactly. The three it does not match are
// `forward.list` (that build carries no forward plugin), `runs.status` (added after the snapshot), and
// `txn.begin` (the session transaction the page begins before terminal read/write/resize; the snapshot predates it).
//
//     the console's names (this list)   33, dotted
//     a live device's catalogue         46, dotted (the same convention; `forward.*` absent on 0.3.292)
//     the agent's declarations          55, underscored — `ToolDef::new("terminal_read", …)` and friends are the
//                                       DECLARATION literals, not the wire names; the wire is dotted, as the live
//                                       catalogue shows. Reading those literals as the vocabulary is what renamed the
//                                       Forward section to `forward_list` for a round (corrected here).
//
// So the inventory is not waiting for permission: it is the census that keeps this list honest while the FOUR unverified
// names wait for a catalogue that can confirm them — `forward.list` ships with a plugin no live build carries,
// `runs.status` is a device tool added after this snapshot was measured, and `txn.begin`/`txn.abort` are the
// transaction the device's current registry declares for the page's umbrella — begun on the first Required
// call and, on the local door, aborted when the page releases its device-scope record.
//
// WHAT IS STILL UNVERIFIED: `forward.list`, `runs.status`, `txn.begin` and `txn.abort`. The live catalogue proves the device's convention is
// dotted; it does not prove the forward plugin's own names until a device ships that plugin, it predates the
// Runs workstream, and the frozen snapshot predates the transaction capability. Until then this list carries four
// entries the catalogue has never shown, and the test below says so
// rather than pretending otherwise.
import { describe, expect, it } from "vitest";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Every tool name `callTool` — or the page manager's internal `sendToolCall` — is handed anywhere
 * under `src/` (tests excluded — they answer, they do not call).
 *
 * Computed ONCE at module load (`CALLED_NAMES` below), not per test. This file used to re-walk
 * and re-read all of `src/` inside each of three tests — four full synchronous scans per file
 * run (the exemptions test alone scanned twice, once per name) — each against vitest's default
 * 5000 ms per-test budget. On a loaded host a cold first scan can eat that budget by itself
 * (registry F13: `TestTimeoutError: Test timed out in 5000ms` at this scan, 2026-12-07), so the
 * census is a file-scoped fixture measured at collection instead: one scan, and a scan that
 * cannot complete still fails the file at import rather than passing quietly. No assertion
 * below changes; only how often the same unchanged tree is re-read.
 */
function scanCalledNames(): Map<string, string[]> {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)));
  const walk = (dir: string): string[] =>
    readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const full = path.join(dir, entry.name);
      return entry.isDirectory() ? walk(full) : [full];
    });
  const out = new Map<string, string[]>();
  for (const file of walk(root)) {
    if (!/\.(ts|tsx)$/.test(file) || /\.test\.(ts|tsx)$/.test(file)) continue;
    const body = readFileSync(file, "utf8");
    for (const match of body.matchAll(/(?:callTool|sendToolCall)\(\s*[^,]+,\s*"([^"]+)"/g)) {
      const list = out.get(match[1]) ?? [];
      list.push(path.relative(root, file));
      out.set(match[1], list);
    }
  }
  return out;
}

/** The one census every test below reads. See `scanCalledNames` for why it is measured once, here. */
const CALLED_NAMES = scanCalledNames();

/**
 * **THE INVENTORY IS MEASURED NOW, NOT TYPED (the hundred-and-eighty-third list).** Every name below used to be a literal in this
 * file, added by hand one round at a time — forty chances to mistype a name that only a live device can refute. It is a
 * SNAPSHOT of what a device advertised (`device-tools.snapshot.json`, measured 2026-11-12 from the then-live
 * `GET /fleet/<id>/tools`). That per-machine route is retired (S5 P1 / D1 / O21, 2026-12-16): the page's catalogue is the
 * console's static `GET /tools`, and this census is FROZEN — `scripts/device-tools-snapshot.sh` refuses to refresh it.
 *
 * **The snapshot records NAMES AND SCHEMAS, never answer shapes** — the fleet answers older shapes than the source tree, and
 * The 2026-11-12 device-wire-shapes spec (historical; git history) is the file that holds those.
 */
type SnapshotTool = { name: string; required: string[]; props: string[] };
const SNAPSHOT = JSON.parse(
  readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), "device-tools.snapshot.json"), "utf8")
) as { release: string; measured_at: string; tools: SnapshotTool[] };

/**
 * **THE NAMES NO MEASURED LIVE BUILD HAS SHOWN.** `forward.list` is called by the Forward section, and no device on this fleet carries
 * the forward plugin (`0.3.292` advertises 46 tools, none of them `forward.*`). `runs.status` is the console's bounded status read;
 * the 2026-11-12 snapshot predates the device's Runs workstream (it holds `runs.exec`/`runs.get`/`runs.list` only). `txn.begin` is
 * the session transaction the page begins before terminal read/write/resize; the frozen snapshot predates the capability, while
 * the device registry declares them today (the local door aborts its device-scope record on release). All four are listed here rather than quietly accepted, so each exemption is visible
 * in the diff when a refreshed catalogue can confirm it.
 */
const NOT_IN_ANY_LIVE_CATALOGUE = ["forward.list", "runs.status", "txn.begin", "txn.abort"] as const;

describe("the console's tool vocabulary", () => {
  it("reads names at all — a scan over nothing must not pass", () => {
    expect(CALLED_NAMES.size).toBeGreaterThan(20);
  });

  it("draws every name it calls from the MEASURED snapshot, or names the exemption", () => {
    const catalogue = new Set(SNAPSHOT.tools.map((tool) => tool.name));
    const exempt = new Set<string>(NOT_IN_ANY_LIVE_CATALOGUE);
    const unknown = [...CALLED_NAMES.keys()].filter((name) => !catalogue.has(name) && !exempt.has(name)).sort();
    expect(unknown, "a name this page calls that no measured catalogue has shown").toEqual([]);
  });

  it("keeps every exemption honest — each is still called, and still absent from the catalogue", () => {
    for (const name of NOT_IN_ANY_LIVE_CATALOGUE) {
      expect(CALLED_NAMES.has(name), `${name} is exempted but no longer called`).toBe(true);
      expect(SNAPSHOT.tools.some((tool) => tool.name === name), `${name} is now in the catalogue — drop the exemption`).toBe(
        false
      );
    }
  });

  it("names the release the snapshot was measured from, so a stale one is visible", () => {
    expect(SNAPSHOT.release).not.toBe("");
    expect(SNAPSHOT.measured_at).toMatch(/^\d{4}-\d{2}-\d{2}$/);
    expect(SNAPSHOT.tools.length).toBeGreaterThan(30);
    // A snapshot with a duplicate name is one a refresh went wrong on.
    const names = SNAPSHOT.tools.map((tool) => tool.name);
    expect(new Set(names).size).toBe(names.length);
  });
});
