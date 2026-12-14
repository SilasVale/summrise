// The browser gate and the page it drives must name the same section headings.
//
// The gate waits for headings by literal name at a heading level, and the page renders them from
// its own literals. Nothing types the two halves together, so a rename on one side is silent until
// CI times out ten seconds later: the machine Overview section was renamed "At a glance" while
// the gate still waited for an h2 "Overview" (CI run 47483304183, 2026-12-05). This guard joins
// them at that seam: every level-2 heading the gate waits for by name must be a heading some
// source file can render.
import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const gate = readFileSync(path.join(web, "scripts", "browser-gate.mjs"), "utf8");

/** Every non-test source file under src/, recursively. */
function sources(dir: string = path.join(web, "src")): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) return sources(full);
    return /\.tsx?$/.test(entry.name) && !/\.test\.tsx?$/.test(entry.name) ? [full] : [];
  });
}

/** Every heading the page can render, from `PageHeading` titles and literal `<h2>` text. */
function declaredHeadings(): Set<string> {
  const declared = new Set<string>();
  for (const file of sources()) {
    const text = readFileSync(file, "utf8");
    for (const match of text.matchAll(/title="([^"]+)"/g)) declared.add(match[1]);
    for (const match of text.matchAll(/<h2[^>]*>([^<>{}]+)<\/h2>/g)) {
      declared.add(match[1].replace(/\s+/g, " ").trim());
    }
  }
  return declared;
}

/** Every level-2 heading the gate waits for by literal name, with its line. */
function awaitedHeadings(): { name: string; where: string }[] {
  const awaited: { name: string; where: string }[] = [];
  const pattern = /getByRole\('heading',\s*\{[^}]*?name:\s*'([^']+)'[^}]*?level:\s*2[^}]*?\}/g;
  for (const match of gate.matchAll(pattern)) {
    const line = gate.slice(0, match.index).split("\n").length;
    awaited.push({ name: match[1], where: `browser-gate.mjs:${line}` });
  }
  return awaited;
}

describe("the browser gate's heading contract", () => {
  it("waits only for level-2 headings the page can render", () => {
    const declared = declaredHeadings();
    const awaited = awaitedHeadings();
    expect(awaited.length).toBeGreaterThan(0);
    for (const { name, where } of awaited) {
      expect(
        declared.has(name),
        `${where} waits for an h2 ${JSON.stringify(name)} that no source file renders`
      ).toBe(true);
    }
  });
});
