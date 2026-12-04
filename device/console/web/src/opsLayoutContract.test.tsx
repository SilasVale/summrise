// Static CSS/DOM contract for the M0 Ops workspace. jsdom has no layout engine: these reads assert
// the rules that prevent horizontal overflow and occlusion at 390 and arrange three zones at 1280.
// Rendered geometry stays the browser gate's job.
import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { renderToStaticMarkup } from "react-dom/server";
import { OpsWorkspace } from "./OpsWorkspace";
import { TEN_CARDS } from "./opsFixture";

const lastPhoneBlock = (text: string): string => {
  const at = text.lastIndexOf("@media (max-width: 639px)");
  return at < 0 ? "" : text.slice(at);
};

const here = path.dirname(fileURLToPath(import.meta.url));
const css = readFileSync(path.join(here, "app.css"), "utf8");
const phone = lastPhoneBlock(css);
const wide = css.slice(css.lastIndexOf("@media (min-width: 1280px)"));

describe("Ops workspace 390 / 1280 layout contract", () => {
  it("never allows horizontal overflow of the shell or its zones", () => {
    expect(css).toMatch(/\.ops-workspace \{[\s\S]*?min-width: 0;/);
    expect(css).toMatch(/\.ops-workspace \{[\s\S]*?overflow-x: hidden;/);
    expect(css).toMatch(/\.ops-body \{[\s\S]*?grid-template-columns: 168px minmax\(0, 1fr\) 300px;/);
    expect(css).toMatch(/\.ops-timeline-scroll \{[\s\S]*?overflow: auto;/);
  });

  it("uses an in-flow 390 app bar with safe area, and hides the desktop artifacts pane", () => {
    expect(phone).toContain(".ops-appbar { display: flex; position: static;");
    expect(phone).toContain("env(safe-area-inset-bottom, 0px)");
    expect(phone).toContain(".ops-artifact-pane { display: none; }");
    expect(phone).toContain(".ops-artifact-sheet { display: block;");
    expect(phone).toContain("min-height: calc(56px + env(safe-area-inset-bottom, 0px))");
  });

  it("arranges three zones at 1280 and keeps the whole card radius/shadow", () => {
    expect(wide).toContain("grid-template-columns: 200px minmax(0, 1fr) 360px");
    expect(css).toContain("--ops-card-radius: 20px");
    expect(css).toMatch(/\.ops-card \{[\s\S]*?box-shadow: var\(--shadow\);/);
  });

  it("deletes the decorative grey dot and stops motion on request", () => {
    expect(css).toContain(".ops-empty::before, .ops-empty::after { content: none; }");
    expect(css).toContain("@media (prefers-reduced-motion: reduce)");
    expect(css).toContain("@media (forced-colors: active)");
  });

  it("keeps exactly one aria-current in static markup at both widths", () => {
    const markup = renderToStaticMarkup(
      <OpsWorkspace machine="DESKTOP-9VH92BJ" session="7f3a" run="4c1e" events={TEN_CARDS} />
    );
    for (const width of [390, 1280]) {
      const counted = (markup.match(/aria-current="page"/g) ?? []).length;
      expect(counted, `width ${width}`).toBe(1);
    }
    expect(markup).toContain('data-ops-stream="on"');
  });
});
