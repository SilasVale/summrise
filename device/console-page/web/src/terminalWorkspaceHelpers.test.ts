// The fallbacks in terminalTheme()/searchDecorations() only run where the sheet is absent
// (jsdom), but they are still a copy of the palette. This test keeps that copy equal to
// tokens.css, the sheet generated from device/ui: a remembered literal once painted the old
// warm terminal palette wherever the sheet did not load. The palette is the source, not memory.
import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { searchDecorations, terminalTheme } from "./terminalWorkspaceHelpers";

const here = path.dirname(fileURLToPath(import.meta.url));
const tokensCss = readFileSync(path.join(here, "tokens.css"), "utf8");

function declared(name: string): string | undefined {
  return tokensCss.match(new RegExp(`--${name}\\s*:\\s*([^;}]+)`))?.[1].trim();
}

/** A token's value with var() chains followed, exactly as the sheet resolves it. */
function resolved(name: string): string {
  let value = declared(name);
  for (let i = 0; i < 10 && value?.startsWith("var("); i++) {
    value = declared(value.slice("var(--".length, -")".length));
  }
  if (!value) throw new Error(`tokens.css does not declare --${name}`);
  return value;
}

const THEME: Record<string, string> = {
  background: "term-canvas", foreground: "ink", cursor: "accent", cursorAccent: "term-canvas",
  selectionBackground: "term-selection", black: "term-black", red: "term-red",
  green: "term-green", yellow: "term-yellow", blue: "term-blue", magenta: "term-magenta",
  cyan: "term-cyan", white: "term-white", brightBlack: "ink-muted",
  brightRed: "term-red", brightGreen: "term-green", brightYellow: "term-yellow",
  brightBlue: "term-blue", brightMagenta: "term-magenta", brightCyan: "term-cyan",
  brightWhite: "ink"
};

const DECORATIONS: Record<string, string> = {
  matchBackground: "term-selection", matchBorder: "accent", matchOverviewRuler: "accent",
  activeMatchBackground: "accent-soft", activeMatchBorder: "accent",
  activeMatchColorOverviewRuler: "accent"
};

describe("the terminal fallback palette", () => {
  it("terminalTheme() falls back to the page's tokens, not a remembered palette", () => {
    const theme = terminalTheme() as Record<string, string>;
    for (const [field, token] of Object.entries(THEME)) {
      expect(theme[field], field).toBe(resolved(token));
    }
  });

  it("searchDecorations() falls back to the page's tokens", () => {
    const decorations = searchDecorations() as Record<string, string>;
    for (const [field, token] of Object.entries(DECORATIONS)) {
      expect(decorations[field], field).toBe(resolved(token));
    }
  });
});
