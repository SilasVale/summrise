import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

/**
 * The address has ONE writer, and it is navigation.ts.
 *
 * Every navigation decision goes through `navigate(mode, hash)`, so the push/replace rule is
 * enforced in one place instead of being re-decided by each handler. A direct `history.pushState`
 * or `location.hash =` anywhere else is exactly how the console accumulated the scattered writers
 * this lane removed; this guard refuses the next one.
 *
 * Tests are exempt: they drive the address on purpose (a test setting a deep link before render).
 */
const here = path.dirname(fileURLToPath(import.meta.url));

/** Every `.ts`/`.tsx` file under `dir`, recursively. */
function sources(dir: string): string[] {
  const found: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) found.push(...sources(full));
    else if (/\.tsx?$/.test(entry.name)) found.push(full);
  }
  return found;
}

/** A direct write to the address: the two History calls and the fragment assignment. */
const DIRECT_WRITER = /\bhistory\s*\.\s*(?:pushState|replaceState)\b|location\s*\.\s*hash\s*=(?!=)/;

describe("one writer owns the address", () => {
  it("no non-test source outside navigation.ts writes history directly", () => {
    const offenders = sources(here)
      .filter((file) => path.basename(file) !== "navigation.ts")
      .filter((file) => !/\.(?:test|spec)\.[jt]sx?$/.test(path.basename(file)))
      .filter((file) => DIRECT_WRITER.test(readFileSync(file, "utf8")))
      .map((file) => path.relative(here, file).replace(/\\/g, "/"))
      .sort();
    expect(offenders).toEqual([]);
  });
});
