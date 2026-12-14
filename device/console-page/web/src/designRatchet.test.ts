// Design rule 10: deletion is part of the design. This is an inventory ratchet, not a target:
// the caps in design-ratchet.json may only move down without an unlocks[] entry, and every raised
// cap has to leave a written reason naming what it replaces. Measured from the live source tree so
// "and also" cannot land silently.
import { describe, expect, it } from "vitest";
import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const ratchetPath = path.join(here, "design-ratchet.json");

type Metric = "destinations" | "deviceTabs" | "railGroups" | "tsxFiles" | "maxTsxLines";

type Unlock = { metric: Metric; reason: string; replaces: string };
type Ratchet = Record<Metric, number> & { version: number; unlocks: Unlock[] };

const METRICS: readonly Metric[] = ["destinations", "deviceTabs", "railGroups", "tsxFiles", "maxTsxLines"];

const ratchet = JSON.parse(readFileSync(ratchetPath, "utf8")) as Ratchet;

/** The quoted members of the array literal a declaration assigns, e.g. DEVICE_TABS = ["a", "b"]. */
function arrayItems(source: string, declaration: string): string[] {
  const start = source.indexOf(declaration);
  if (start < 0) throw new Error(`design ratchet: ${declaration} is no longer in Rail.tsx; update the measurement`);
  const equals = source.indexOf("=", start);
  const open = source.indexOf("[", equals);
  const close = source.indexOf("]", open);
  if (equals < 0 || open < 0 || close < 0) throw new Error(`design ratchet: cannot read the array assigned by ${declaration}`);
  return [...source.slice(open + 1, close).matchAll(/"([^"]+)"/g)].map((match) => match[1]);
}

/** Every non-test .tsx under src/, with its line count. */
function tsxInventory(): { files: number; maxLines: number } {
  const found: { file: string; lines: number }[] = [];
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (entry.name.endsWith(".tsx") && !entry.name.endsWith(".test.tsx") && !entry.name.endsWith(".spec.tsx")) {
        const source = readFileSync(full, "utf8");
        // A trailing newline ends the last line; count lines the way wc -l does.
        found.push({ file: path.relative(here, full), lines: source.split("\n").length - (source.endsWith("\n") ? 1 : 0) });
      }
    }
  };
  walk(here);
  if (!found.length) throw new Error("design ratchet: no .tsx files measured");
  return { files: found.length, maxLines: Math.max(...found.map((entry) => entry.lines)) };
}

function measured(): Record<Metric, number> {
  const rail = readFileSync(path.join(here, "Rail.tsx"), "utf8");
  const tsx = tsxInventory();
  return {
    // Four global destinations plus the selected-machine destination.
    destinations: arrayItems(rail, "const GLOBAL_PAGES").length + 1,
    deviceTabs: arrayItems(rail, "export const DEVICE_TABS").length,
    // Workspace group and the selected-machine group; the label is the group's declaration.
    railGroups: rail.match(/rail-group-label/g)?.length ?? 0,
    tsxFiles: tsx.files,
    maxTsxLines: tsx.maxLines
  };
}

const current = measured();

const RATCHET_HINT =
  "A cap may be raised only with an unlocks[] entry: { metric, reason, replaces } (升级 cap 必须写 unlocks[].replaces).";

describe("design inventory ratchet (rule 10)", () => {
  it("declares exactly the measured metrics and a version", () => {
    expect(ratchet.version).toBe(1);
    expect(Object.keys(ratchet).filter((key) => !["$comment", "version", "unlocks", ...METRICS].includes(key))).toEqual([]);
    for (const metric of METRICS) expect(typeof ratchet[metric], metric).toBe("number");
  });

  it("keeps every metric at or under its cap", () => {
    for (const metric of METRICS) {
      const value = current[metric];
      const cap = ratchet[metric];
      expect(value, `${metric} is ${value}, above its cap ${cap}. ${RATCHET_HINT}`).toBeLessThanOrEqual(cap);
    }
  });

  it("validates every unlock entry", () => {
    expect(Array.isArray(ratchet.unlocks)).toBe(true);
    const seen = new Set<Metric>();
    for (const [index, unlock] of ratchet.unlocks.entries()) {
      expect(Object.keys(unlock).sort(), `unlocks[${index}] fields`).toEqual(["metric", "reason", "replaces"]);
      expect(METRICS, `unlocks[${index}].metric`).toContain(unlock.metric);
      expect(unlock.reason.trim().length, `unlocks[${index}].reason must say why`).toBeGreaterThan(0);
      expect(unlock.replaces.trim().length, `unlocks[${index}].replaces must name what was deleted or why it is not a second thing`).toBeGreaterThan(0);
      expect(seen.has(unlock.metric), `unlocks[${index}]: duplicate entry for ${unlock.metric}`).toBe(false);
      seen.add(unlock.metric);
    }
  });

  it("requires an unlock for any cap that carries unjustified headroom", () => {
    // A cap above today's measurement is headroom: it pre-authorises growth. That is exactly the
    // silent raise this ratchet exists to prevent, so it needs a written unlock. A cap raised in
    // the same change that grows the inventory equals the new measurement; there the unlock is
    // validated above and the raise is reviewed in the diff.
    const unlocked = new Set(ratchet.unlocks.map((unlock) => unlock.metric));
    for (const metric of METRICS) {
      if (ratchet[metric] > current[metric]) {
        expect(unlocked.has(metric), `${metric} cap ${ratchet[metric]} is above the measured ${current[metric]} with no unlocks[] entry. ${RATCHET_HINT}`).toBe(true);
      }
    }
  });
});
