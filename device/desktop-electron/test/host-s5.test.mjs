// S5 conformance pins for the host page and the offline shell.
//
// The DOM fixture (test/fixtures/dom.mjs) is deliberately not a browser: it has
// no CSS engine and no layout, so a computed-style assertion is not possible
// here. What IS possible is pinning the sheets the two documents really load:
// host.html links host.css, offline.html carries its own inline style. These
// assertions read those exact sources and pin the S5 light layer
// (design-system-s5.md §0, §1, §5, §6.1) without re-deriving it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const root = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, root), "utf8");
const hostCss = read("src/host.css");
const hostHtml = read("src/host.html");
const offline = read("src/offline.html");
const offlineStyle = offline.slice(offline.indexOf("<style>"), offline.indexOf("</style>"));

/// The S5 layer is appended after the A3 declarations, so it is delimited by its
/// own marker comment: everything from the marker on is the S5 override.
function s5Layer(source) {
  const at = source.indexOf("S5 light alignment");
  assert.notEqual(at, -1, "the S5 layer is marked in the sheet");
  return source.slice(at);
}

test("host.css layers S5 over A3: white ground, ink text, hairline", () => {
  const layer = s5Layer(hostCss);
  assert.match(layer, /--bg:\s*#ffffff/, "the canvas is pure white");
  assert.match(layer, /--surface:\s*#ffffff/, "surfaces are white, not warm paper");
  assert.match(layer, /--sidebar:\s*#ffffff/, "the sidebar is flat white");
  assert.match(layer, /--ink:\s*#1d1d1f/, "the S5 ink");
  assert.match(layer, /--line:\s*#ececf0/, "the S5 hairline");
  assert.match(layer, /--accent:\s*#1d1d1f/, "the primary is ink, not rust");
});

test("the viewport card is a 20px S5 card with the soft ambient shadow", () => {
  const layer = s5Layer(hostCss);
  assert.match(layer, /--radius-card:\s*20px/);
  assert.match(layer, /--shadow:\s*0 8px 30px rgba\(17,17,26,\.06\), 0 2px 8px rgba\(17,17,26,\.04\)/);
  assert.match(layer, /\.viewport-column\s*\{[^}]*border-radius:\s*var\(--radius-card\)/);
  assert.match(layer, /\.viewport-column\s*\{[^}]*box-shadow:\s*var\(--shadow\)/);
});

const BRAND_SVG = '<svg class="brand-mark" viewBox="0 0 48 48" aria-hidden="true" focusable="false">';
const LIGHT_TILE = '<rect x="1" y="1" width="46" height="46" rx="10" fill="#FFFFFF" stroke="#121214" stroke-width="2"/>';
const INK_S = /<path d="M32\.5 17[^"]*" fill="none" stroke="#121214"/;
const ORANGE_ARC = /<path d="M27\.5 7\.65[^"]*" fill="none" stroke="#e8590c"/;

test("both documents carry the approved light inline SVG brand mark, not terracotta", () => {
  for (const [name, html] of [["host.html", hostHtml], ["offline.html", offline]]) {
    assert.equal(html.split(BRAND_SVG).length - 1, 1, `${name} carries exactly one inline brand mark`);
    assert.ok(html.includes(LIGHT_TILE), `${name} has the white #FFFFFF rounded tile with the ink border`);
    assert.match(html, INK_S, `${name} has the ink #121214 squared S`);
    assert.match(html, ORANGE_ARC, `${name} has the orange #e8590c sun arc`);
    assert.doesNotMatch(html, /<span class="brand-mark"/, `${name} has no text monogram`);
    assert.doesNotMatch(html, /#b4451f|terracotta/i, `${name} carries no terracotta`);
  }
  for (const [name, source] of [["host.css", hostCss], ["offline.html", offlineStyle]]) {
    assert.doesNotMatch(source, /#b4451f|terracotta/i, `${name} carries no terracotta colour or note`);
    assert.match(source, /\.brand-mark\s*\{[^}]*width:\s*32px[^}]*height:\s*32px/, `${name} sizes the inline mark at 32px`);
    assert.doesNotMatch(source, /\.brand-mark\s*\{[^}]*background:/, `${name} paints no background behind the inline mark`);
  }
});

test("the S5 layer adds no manual theme: the shell stays one light scheme", () => {
  assert.match(hostCss, /color-scheme:\s*light/);
  assert.match(offlineStyle, /color-scheme:\s*light/);
  for (const source of [hostCss, offlineStyle]) {
    assert.doesNotMatch(source, /data-theme/, "no chosen theme attribute");
    assert.doesNotMatch(source, /localStorage/, "no stored theme choice");
  }
});

test("the offline shell layers S5 over its inline A3 palette", () => {
  const layer = s5Layer(offlineStyle);
  assert.match(layer, /body\s*\{[^}]*background:\s*#ffffff/);
  assert.match(layer, /\.requested-device\s*\{[^}]*border-radius:\s*20px/);
  assert.match(layer, /\.requested-device\s*\{[^}]*box-shadow:\s*0 8px 30px/);
  assert.match(layer, /#retry\s*\{[^}]*background:\s*#1d1d1f/, "the recovery action is ink primary");
});
