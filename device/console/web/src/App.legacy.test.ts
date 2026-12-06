// Flag-off preservation guard: the legacy return subtree is byte-identical to base 80a132e7.
// The hash covers the whole tail from the legacy shell return to EOF, so no copy or helper drift
// can pass silently. The flag gate's own behaviour is covered by opsFlag/OpsWorkspace live tests.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const here = path.dirname(fileURLToPath(import.meta.url));
const MARKER = '  return (\n    <div className="shell workspace-frame"';
const BASE_SHA = "b2cd66f58e10aa537759a02ff2814b2d84c85b78188e96aeaf9b864401c168de";

describe("flag-off legacy page", () => {
  it("keeps the legacy return subtree byte-identical to the C6 base", () => {
    const source = readFileSync(path.join(here, "App.tsx"), "utf8");
    const at = source.indexOf(MARKER);
    expect(at, "the legacy shell return still exists").toBeGreaterThan(0);
    const hash = createHash("sha256").update(source.slice(at)).digest("hex");
    expect(hash).toBe(BASE_SHA);
  });
});
