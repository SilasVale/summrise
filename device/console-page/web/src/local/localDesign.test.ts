// Design D visual guard for the local page (operator decision D1, 2026-12-19; design/page.md §2.2):
// white ground, ink `#121214` as the ONE functional accent, orange only for the brand arc
// (`#e8590c`) and confirmation (`#c2410c` CTA + amber wait tint), neutral silver-glass stage,
// monochrome Dock, no blue functional accent, semantic hues only with text labels. This reads the
// approved stylesheets (`local.css` palette + `ai.css` composition) and measures WCAG pairs; the
// real-browser `gate:local` separately asserts the rendered chrome.
import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const localCss = readFileSync(path.join(here, "local.css"), "utf8");
const aiCss = readFileSync(path.join(here, "ai.css"), "utf8");

/** The literal token block in local.css: the one palette declaration. */
function token(name: string): string {
  const match = new RegExp(`--${name}\\s*:\\s*([^;]+);`).exec(localCss.slice(0, localCss.indexOf("/* ── Frame")));
  if (!match) throw new Error(`local.css token --${name} is not declared`);
  return match[1]!.trim().toLowerCase();
}

function rgb(hex: string): [number, number, number] {
  const value = hex.replace("#", "");
  return [0, 2, 4].map((at) => parseInt(value.slice(at, at + 2), 16)) as [number, number, number];
}

function luminance(hex: string): number {
  const [r, g, b] = rgb(hex).map((channel) => {
    const c = channel / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(foreground: string, background: string): number {
  const a = luminance(foreground);
  const b = luminance(background);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

function hsl(hex: string): { hue: number; chroma: number; saturation: number } {
  const [r, g, b] = rgb(hex).map((channel) => channel / 255) as [number, number, number];
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const chroma = max - min;
  let hue = 0;
  if (chroma > 0) {
    if (max === r) hue = ((g - b) / chroma) % 6;
    else if (max === g) hue = (b - r) / chroma + 2;
    else hue = (r - g) / chroma + 4;
    hue *= 60;
    if (hue < 0) hue += 360;
  }
  const lightness = (max + min) / 2;
  const saturation = chroma === 0 ? 0 : chroma / (1 - Math.abs(2 * lightness - 1));
  return { hue, chroma, saturation };
}

describe("Option D palette: monochrome/ink + orange brand/confirmation only", () => {
  it("declares the approved D values once in local.css", () => {
    expect(token("lf-bg")).toBe("#ffffff");
    expect(token("lf-ink")).toBe("#121214");
    // Ink is the functional accent everywhere it used to be orange/blue.
    for (const name of ["lf-accent", "lf-accent-text", "s5-focus", "focus-ring", "accent", "sidebar-focus", "accent-on-soft"]) {
      expect(token(name), `--${name} must be ink under D`).toBe("#121214");
    }
    // Orange survives only as brand and confirmation.
    expect(token("lf-brand")).toBe("#e8590c");
    expect(token("lf-confirm")).toBe("#c2410c");
    expect(token("lf-wait-bg")).toBe("#fff9ee");
    expect(token("lf-wait-soft")).toBe("#ffefd2");
    expect(token("lf-wait-line")).toBe("#f2d6a8");
    expect(token("lf-wait-text")).toBe("#7d5800");
    // The stage is neutral silver/white glass, never blue/purple and never orange.
    for (const name of ["lf-stage-1", "lf-stage-2", "lf-stage-3", "lf-stage-4"]) {
      const { chroma } = hsl(token(name));
      expect(chroma, `--${name} must stay neutral`).toBeLessThanOrEqual(0.12);
    }
    // Semantic dots keep AA text colours and are always paired with a word in the components.
    expect(token("lf-ok")).toBe("#178a57");
    expect(token("lf-ok-text")).toBe("#146c37");
    expect(token("lf-danger")).toBe("#b42318");
  });

  it("holds WCAG AA (4.5:1) on every text pair the D chrome draws", () => {
    const pairs: [string, string, string][] = [
      ["ink on white", token("lf-ink"), token("lf-bg")],
      ["muted on white", token("lf-muted"), token("lf-bg")],
      ["faint on white", token("lf-faint"), token("lf-bg")],
      ["muted on surface", token("lf-muted"), token("lf-surface")],
      ["muted on surface-3", token("lf-muted"), token("lf-surface-3")],
      ["ink on surface-3", token("lf-ink"), token("lf-surface-3")],
      ["white on confirm CTA", "#ffffff", token("lf-confirm")],
      ["confirm ink on confirm soft", token("lf-confirm-ink"), token("lf-confirm-soft")],
      ["wait text on wait bg", token("lf-wait-text"), token("lf-wait-bg")],
      ["wait text on wait soft", token("lf-wait-text"), token("lf-wait-soft")],
      ["wait text on confirm soft", token("lf-wait-text"), token("lf-confirm-soft")],
      ["ok text on ok soft", token("lf-ok-text"), token("lf-ok-soft")],
      ["danger on danger soft", token("lf-danger"), token("lf-danger-soft")],
      ["ink on wait soft", token("lf-ink"), token("lf-wait-soft")],
      ["white on ink (dock active, tooltips)", "#ffffff", token("lf-ink")]
    ];
    for (const [label, foreground, background] of pairs) {
      expect(contrast(foreground, background), `${label}: ${foreground} on ${background}`).toBeGreaterThanOrEqual(4.5);
    }
    // The confirm CTA is the exact AA pair the operator decision names (5.18:1).
    expect(contrast("#ffffff", "#c2410c")).toBeCloseTo(5.18, 1);
  });

  it("has no blue/purple functional hue and restricts orange to brand/confirmation", () => {
    // Every literal colour in both stylesheets must be neutral, or in the warm orange/amber/red
    // family, or a semantic green. (Traffic-light window dots are the tiny red/yellow/green
    // exception kept from the mockup; the D guard never sees them as chrome because they are
    // aria-hidden decoration on the window bar.)
    const sources: [string, string][] = [
      ["local.css", localCss],
      ["ai.css", aiCss]
    ];
    for (const [name, source] of sources) {
      const hexes = source.match(/#[0-9a-fA-F]{3,8}\b/g) ?? [];
      for (const raw of hexes) {
        const value = raw.toLowerCase();
        if (value.length === 4) continue; // 3-digit: none declared; skip safely
        if (value.length !== 7) continue;
        const { hue, chroma } = hsl(value);
        if (chroma <= 0.14) continue; // neutral grey / near-white
        const warm = hue <= 50; // red / orange / amber / yellow
        const green = hue >= 100 && hue <= 160; // semantic ok
        expect(warm || green, `${name}: ${value} has hue ${hue.toFixed(0)}° (blue/purple/cyan is forbidden under D)`).toBe(true);
      }
    }
    // ai.css is composition only: it may not carry a literal colour at all.
    expect(aiCss).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(/i);
    // No blue token names survive as functional accents.
    expect(localCss).not.toMatch(/--lf-(blue|accent-blue|focus-blue)/);
  });

  it("uses ink for functional controls and confirm orange only on the allow-once CTA / badges", () => {
    // Focus ring is ink 2px + offset.
    expect(aiCss).toMatch(/outline:\s*2px solid var\(--focus-ring\);\s*\n\s*outline-offset:\s*2px/);
    // Follow switch on = ink; primary/pause/takeover = ink (no orange).
    expect(localCss).toMatch(/\.lf-follow-btn\[aria-checked="true"\] \.lf-switch\s*\{\s*background:\s*var\(--lf-ink\)/);
    // Confirm CTA: white on #c2410c, only in the approval card.
    expect(aiCss).toMatch(/\.lf-approval-btn-confirm\s*\{[^}]*background:\s*var\(--lf-confirm\);[^}]*color:\s*var\(--lf-bg\)/);
    expect(aiCss).toMatch(/\.lf-approval-btn-confirm:hover\s*\{[^}]*background:\s*var\(--lf-confirm-ink\)/);
    // Confirm orange is limited to the allow-once CTA in the sidebar and the pending Dock badge;
    // links, nav, window tabs and follow controls use ink.
    for (const line of aiCss.split("\n")) {
      if (!line.includes("var(--lf-confirm)")) continue;
      expect(line.trim().startsWith(".lf-approval-btn-confirm"), `confirm orange outside the CTA: ${line}`).toBe(true);
    }
    for (const line of localCss.split("\n")) {
      if (!line.includes("var(--lf-confirm)")) continue;
      expect(/\.(?:lf-btn-confirm|lf-dock-badge)/.test(line), `confirm orange outside CTA/badge: ${line}`).toBe(true);
    }
    expect(localCss).toMatch(/\.lf-dock-badge\s*\{[^}]*background:\s*var\(--lf-confirm\)/);
    // Wait amber tint stays on waiting/approval states only.
    expect(aiCss).toMatch(/\.lf-approval\s*\{[^}]*border:\s*1px solid var\(--lf-wait-line\)/);
    expect(aiCss).toMatch(/\.lf-step\[data-lf-step-state="waiting"\]\s*\{[^}]*var\(--lf-wait-line\)/);
  });

  it("keeps the stage neutral glass and the Dock monochrome", () => {
    // Stage: radial white + neutral silver gradients over the stage tokens, no blue/purple.
    const stage = /\.lf-stage\s*\{(?<body>[^}]*)\}/.exec(localCss)?.groups?.body ?? "";
    expect(stage).toContain("var(--lf-stage-1)");
    expect(stage).toContain("var(--lf-stage-2)");
    for (const hex of stage.match(/#[0-9a-fA-F]{6}\b/g) ?? []) {
      expect(hsl(hex).chroma, `stage gradient ${hex} must be neutral`).toBeLessThanOrEqual(0.12);
    }
    // Dock: active = ink, inactive neutral; only the pending badge uses confirm orange.
    expect(localCss).toMatch(/\.lf-dock-btn\[data-lf-dock-active="true"\]\s*\{[^}]*var\(--lf-ink\)/);
    expect(localCss).toMatch(/\.lf-dock-btn\s*\{[^}]*linear-gradient\(160deg, var\(--lf-surface-3\), var\(--lf-line\)\)/);
  });

  it("removes the in-page navigation strip and keeps the D shell grid", () => {
    const app = readFileSync(path.join(here, "LocalApp.tsx"), "utf8");
    expect(app).not.toMatch(/nav className="lf-tabs"|lf-workspace-tab/);
    // Reference width: 208px rail, 320px AI-ops column; compact: 64px rail, 300px ops.
    expect(localCss).toMatch(/\.lf-workspace\s*\{[^}]*grid-template-columns:\s*320px minmax\(0, 1fr\)/);
    expect(localCss).toMatch(/\.lf-shell\s*\{[^}]*grid-template-columns:\s*208px minmax\(0, 1fr\)/);
    expect(localCss).toMatch(/@media \(max-width: 1439px\)[\s\S]*?\.lf-workspace\s*\{\s*grid-template-columns:\s*300px minmax\(0, 1fr\)/);
    expect(localCss).toMatch(/@media \(max-width: 980px\)/);
    expect(localCss).toMatch(/@media \(max-width: 640px\)/);
    // The brand lives in the topbar (which spans the shell); the rail no longer paints it.
    expect(localCss).toMatch(/\.lf-topbar\s*\{[^}]*grid-column:\s*1 \/ -1/);
    expect(localCss).toMatch(/\.lf-topbar \.lf-brand\s*\{/);
    // The old in-page tab-strip rules were removed from the D shell stylesheet.
    expect(localCss).not.toMatch(/\.lf-tabs\s*\{|\.lf-tab\s*\{/);
  });

  it("keeps AI-ops motion explained in 120 ms and stops the spinner under reduced motion", () => {
    expect(aiCss).not.toMatch(/transition:\s*all\b/);
    for (const match of aiCss.matchAll(/transition:[^;]+;/g)) {
      const value = match[0];
      expect(value).toMatch(/var\(--dur-interaction\)/);
      expect(value).not.toMatch(/\b(?:50|300|500|800)ms\b/);
    }
    expect(aiCss).toMatch(/@keyframes lf-spin/);
    expect(aiCss).toMatch(/@media \(prefers-reduced-motion: reduce\)\s*\{\s*\.lf-spin\s*\{\s*animation:\s*none;/);
    // The running state keeps its text label (`进行中` / `AI 正在操作`) alongside the spinner.
    expect(aiCss).not.toMatch(/\.lf-spin\s*\{[^}]*content:/);
  });
});
