// Static CSS/DOM contract for the M0 Ops workspace. jsdom has no layout engine: these are source
// and rendered-markup assertions, NOT painted screenshots and NOT proof of occlusion or contrast.
// Real geometry remains the browser gate's job.
import { describe, expect, it } from "vitest";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { renderToStaticMarkup } from "react-dom/server";
import { OpsWorkspace } from "./OpsWorkspace";
import { TEN_CARDS } from "./opsFixture";

const here = path.dirname(fileURLToPath(import.meta.url));
const css = readFileSync(path.join(here, "app.css"), "utf8");

/** Balanced-brace extraction of the LAST media block: a bare `lastIndexOf` slice could match
 * an earlier block of the same query and pass against the wrong rules. */
function mediaBlock(query: string): string {
  const at = css.lastIndexOf(query);
  if (at < 0) return "";
  let depth = 0;
  let started = false;
  for (let i = at; i < css.length; i += 1) {
    if (css[i] === "{") { depth += 1; started = true; }
    else if (css[i] === "}") {
      depth -= 1;
      if (started && depth === 0) return css.slice(at, i + 1);
    }
  }
  return css.slice(at);
}

const phone = mediaBlock("@media (max-width: 639px)");
const wide = mediaBlock("@media (min-width: 1280px)");

describe("Ops workspace 390 / 1280 static layout contract", () => {
  it("uses one no-overflow shell whose two breakpoints declare different arrangements", () => {
    expect(css).toMatch(/\.ops-workspace \{[\s\S]*?min-width: 0;/);
    expect(css).toMatch(/\.ops-workspace \{[\s\S]*?overflow-x: hidden;/);
    expect(css).toMatch(/\.ops-body \{[\s\S]*?grid-template-columns: 168px minmax\(0, 1fr\) 300px;/);
    expect(phone).not.toBe(wide);
    expect(phone).toContain(".ops-body { display: flex; flex-direction: column;");
    expect(wide).toContain("grid-template-columns: 200px minmax(0, 1fr) 360px");
  });

  it("declares the 390 in-flow app bar with all four destinations and the artifact sheet", () => {
    expect(phone).toContain(".ops-appbar { display: flex; position: static;");
    expect(phone).toContain("min-height: calc(56px + env(safe-area-inset-bottom, 0px))");
    expect(phone).toContain(".ops-artifact-pane { display: none; }");
    expect(phone).toContain(".ops-artifact-sheet { display: block;");
    // Distinct destinations are asserted on rendered markup in OpsWorkspace.test.tsx.
  });

  it("keeps the Ops rail a current page with no pressed filter, and writes static render snapshots", () => {
    const markup = renderToStaticMarkup(
      <OpsWorkspace machine="DESKTOP-9VH92BJ" session="7f3a" run="4c1e" events={TEN_CARDS} wired />
    );
    // One assertion, not a loop over identical markup: width is a CSS concern checked above.
    // O17: the rail is navigation, so the active entry is the current page and never a pressed
    // toggle. The app bar keeps its own pressed filter semantics.
    expect(markup.match(/aria-current="page"/g)).toHaveLength(1);
    expect(markup).toContain('data-ops-nav="ops" aria-current="page"');
    expect(markup).not.toMatch(/data-ops-nav="[^"]*"[^>]*aria-pressed/);
    expect(markup).toContain('data-ops-stream="on"');
    expect(markup).toContain('data-wired="true"');

    // Hermetic artifact: a private temp dir exists on this machine and on the CI runner. The old
    // ../../../../../../sdd path only existed in the local worktree and failed on the runner with
    // ENOENT. These files are NOT screenshots — no Chrome/browser gate was run for this task.
    const out = mkdtempSync(path.join(tmpdir(), "m0-t5-ops-static-"));
    try {
      for (const width of [390, 1280]) {
        const file = path.join(out, `m0-t5-ops-static-${width}.html`);
        writeFileSync(file,
          `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=${width}, initial-scale=1">\n` +
          `<!-- Static DOM render, NOT a painted screenshot (no Chrome dependency in M0-T5). -->\n</head><body>${markup}</body></html>\n`);
        expect(readFileSync(file, "utf8")).toContain(`width=${width}, initial-scale=1`);
      }
    } finally {
      rmSync(out, { recursive: true, force: true });
    }
  });

  it("deletes the decorative grey dot and stops motion on request", () => {
    expect(css).toContain(".ops-empty::before, .ops-empty::after { content: none; }");
    expect(css).toContain("@media (prefers-reduced-motion: reduce)");
    expect(css).toContain("@media (forced-colors: active)");
  });
});
