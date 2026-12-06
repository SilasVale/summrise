// Flag-off preservation guard: the legacy return subtree is byte-identical to base 80a132e7,
// rebaselined once by the round-21 one-noun sweep (device -> machine copy only).
// The hash covers the whole tail from the legacy shell return to EOF, so no copy or helper drift
// can pass silently. The flag gate's own behaviour is covered by opsFlag/OpsWorkspace live tests.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const here = path.dirname(fileURLToPath(import.meta.url));
const MARKER = '  return (\n    <div className="shell workspace-frame"';
const BASE_SHA = "4a27b7e44f9cc4503152c92ba50e0e8d5afba5464293d1d8d3931aa66d9585a4";

describe("flag-off legacy page", () => {
  it("keeps the legacy return subtree byte-identical to the C6 base", () => {
    const source = readFileSync(path.join(here, "App.tsx"), "utf8");
    const at = source.indexOf(MARKER);
    expect(at, "the legacy shell return still exists").toBeGreaterThan(0);
    const hash = createHash("sha256").update(source.slice(at)).digest("hex");
    expect(hash).toBe(BASE_SHA);
  });
});
