// The S5 secondary-control hover boundary, measured from the sheet the host loads.
//
// The DOM fixture has no CSS engine, so this reads `src/host.css` itself: the shared
// `button, select, input` rule paints every control boundary with `--control-line`,
// and `button:hover:not(:disabled)` repaints that control's ground with
// `--accent-wash`. Those two declarations are the pair under WCAG 1.4.11: a UI
// control boundary needs 3:1 against the surface it actually sits on. The S5
// `:root` block wins the cascade over the earlier A3 block, so its token values
// are the ones the operator sees.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const root = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, root), "utf8");
const hostCss = read("src/host.css");

/// Everything after the S5 marker is the override layer; it is the cascade winner.
function s5Layer(source) {
  const at = source.indexOf("S5 light alignment");
  assert.notEqual(at, -1, "the S5 layer is marked in the sheet");
  return source.slice(at);
}

/// Hex custom properties declared in the first `:root` of a layer.
function rootTokens(layer) {
  const start = layer.indexOf(":root");
  assert.notEqual(start, -1, "the layer declares a :root palette");
  const open = layer.indexOf("{", start);
  let depth = 0;
  let close = open;
  for (let i = open; i < layer.length; i++) {
    if (layer[i] === "{") depth++;
    else if (layer[i] === "}") {
      depth--;
      if (depth === 0) { close = i; break; }
    }
  }
  const tokens = new Map();
  for (const m of layer.slice(open + 1, close).matchAll(/(--[a-z0-9-]+)\s*:\s*(#[0-9a-fA-F]{3,8})\s*;/gi)) {
    tokens.set(m[1], m[2]);
  }
  return tokens;
}

/// A rule body by exact selector, so the assertion cannot latch on to a comment.
function ruleBody(source, selector) {
  const re = /\{/g;
  let m;
  while ((m = re.exec(source))) {
    let s = m.index - 1;
    while (s >= 0 && source[s] !== "}" && source[s] !== "{" && source[s] !== ";") s--;
    const found = source.slice(s + 1, m.index).replace(/\/\*[\s\S]*?\*\//g, " ").replace(/\s+/g, " ").trim();
    if (found !== selector) continue;
    let depth = 0;
    let close = m.index;
    for (let i = m.index; i < source.length; i++) {
      if (source[i] === "{") depth++;
      else if (source[i] === "}") {
        depth--;
        if (depth === 0) { close = i; break; }
      }
    }
    return source.slice(m.index + 1, close);
  }
  assert.fail(`host.css has no rule for ${selector}`);
}

/// WCAG 2.x relative luminance and contrast ratio (sRGB).
const chan = (v) => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
function luminance(hex) {
  const h = hex.replace("#", "");
  const full = h.length === 3 ? [...h].map((c) => c + c).join("") : h;
  const rgb = [0, 2, 4].map((i) => parseInt(full.slice(i, i + 2), 16));
  return 0.2126 * chan(rgb[0]) + 0.7152 * chan(rgb[1]) + 0.0722 * chan(rgb[2]);
}
function contrast(fg, bg) {
  const a = luminance(fg);
  const b = luminance(bg);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

test("the S5 secondary-button hover boundary meets the 3:1 non-text floor", () => {
  const layer = s5Layer(hostCss);
  const tokens = rootTokens(layer);

  // The two declarations really are the boundary and the ground it is painted on.
  assert.match(ruleBody(hostCss, "button, select, input"), /border:\s*1px solid var\(--control-line\)/);
  assert.match(ruleBody(hostCss, "button:hover:not(:disabled)"), /background:\s*var\(--accent-wash\)/);
  assert.equal(tokens.get("--accent-wash"), "#f2f2f5", "S5 fixes the wash; the boundary is what may move");

  const fg = tokens.get("--control-line");
  assert.ok(fg, "S5 declares --control-line");
  const ratio = contrast(fg, tokens.get("--accent-wash"));
  assert.ok(
    ratio >= 3,
    `--control-line ${fg} on --accent-wash #f2f2f5 is ${ratio.toFixed(2)}:1, below the 3:1 non-text floor`,
  );
});
