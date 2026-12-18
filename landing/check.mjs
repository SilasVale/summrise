#!/usr/bin/env node
// Summrise landing page — the checks that keep two languages and one page honest.
//
// No dependencies: this static gate runs on a checkout with no npm install.
// The real-browser local-page proof is device/console-page/web/scripts/gate-local.mjs.
//
//   node check.mjs
//
// What it proves:
//   1. every data-i18n key in the markup has a Chinese string, and every Chinese string is used
//      (an unused translation is a string nobody can see; a missing one is English leaking out);
//   2. ids are unique and every in-page anchor resolves;
//   3. local assets referenced by the page exist (fingerprinted or plain names both resolve);
//   4. the page has its one language switch, its title, its description and the LIGHT N3b brand
//      mark (white tile, ink border/S, orange arc) in the header, footer and SVG favicon;
//   5. no placeholder text survived into the deliverable;
//   6. every text/surface contrast pair in BOTH light and dark tokens clears WCAG AA 4.5:1,
//      and every control boundary clears WCAG 1.4.11 non-text 3:1;
//   7. the download rows, the hero preview image and the no-JS state are present;
//   8. the social card is a 1200x630 PNG and both social URLs point at it;
//   9. the page carries no reference to the retired console.saisi.online operator view.
//  10. retired host-shaped copy is checked by scripts/check-hostless-copy.mjs (the page's rendered
//      strings by the page jsdom suite); this gate owns the page's languages, anchors and brand.
import { readFileSync, existsSync, readdirSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

const root = dirname(fileURLToPath(import.meta.url));
const publicDir = resolve(root, "public");
const assetsDir = resolve(publicDir, "assets");
const html = readFileSync(resolve(publicDir, "index.html"), "utf8");

const failures = [];
const fail = (msg) => failures.push(msg);

// A fingerprinted asset is `name.<10 hex>.ext`; the unhashed source name also resolves.
const assetFiles = readdirSync(assetsDir);
function pickAsset(base, ext) {
  const escaped = base.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const re = new RegExp(`^${escaped}(?:\\.[a-f0-9]{10})?\\.${ext}$`);
  const found = assetFiles.find((f) => re.test(f));
  if (!found) fail(`asset missing: assets/${base}.${ext}`);
  return found ? resolve(assetsDir, found) : null;
}
function readAsset(base, ext) {
  const path = pickAsset(base, ext);
  return path ? readFileSync(path, "utf8") : "";
}

/* ---------- 1. translations ---------- */

const sandbox = { window: {} };
vm.runInNewContext(readAsset("lang-zh", "js"), sandbox);
const zh = sandbox.window.SUMMRISE_ZH;
if (!zh || typeof zh !== "object") fail("assets/lang-zh.6f1cc4f399.js did not define window.SUMMRISE_ZH");

const used = new Set();
for (const m of html.matchAll(/data-i18n(?:-(?:alt|aria-label))?="([^"]+)"/g)) {
  if (used.has(m[1])) fail(`data-i18n key used twice: ${m[1]}`);
  used.add(m[1]);
}
// a string may be used from the script as well as from the markup (the release states)
const script = readAsset("site", "js");
for (const m of script.matchAll(/ZH\["([^"]+)"\]/g)) used.add(m[1]);

for (const key of used) if (!(key in zh)) fail(`missing Chinese string: ${key}`);
for (const key of Object.keys(zh)) if (!used.has(key)) fail(`unused Chinese string: ${key}`);

/* ---------- 2. ids and anchors ---------- */

const ids = new Set();
for (const m of html.matchAll(/\sid="([^"]+)"/g)) {
  if (ids.has(m[1])) fail(`duplicate id: ${m[1]}`);
  ids.add(m[1]);
}
for (const m of html.matchAll(/href="#([^"]+)"/g)) {
  if (!ids.has(m[1])) fail(`anchor points at no id: #${m[1]}`);
}

/* ---------- 3. local assets ---------- */

for (const m of html.matchAll(/(?:src|href|srcset)="(?!https?:|#|mailto:)([^"]+)"/g)) {
  for (const ref of m[1].split(",").map((s) => s.trim().split(" ")[0])) {
    if (!ref) continue;
    const path = resolve(publicDir, ref);
    if (!existsSync(path)) fail(`local asset missing: ${ref}`);
  }
}

/* ---------- 4. the page's own furniture ---------- */

if (!/<html lang="en"/.test(html)) fail('the page must default to lang="en"');
if (!html.includes('id="lang-toggle"')) fail("no language switch (#lang-toggle)");
if (!/<title>[^<]{10,}<\/title>/.test(html)) fail("missing or too-short <title>");
if (!/<meta name="description" content="[^"]{40,}"/.test(html)) fail("missing or too-short meta description");
if (!/<script src="assets\/lang-zh(?:\.[a-f0-9]{10})?\.js"><\/script>/.test(html)) fail("lang-zh.6f1cc4f399.js is not loaded");
if (!/<script src="assets\/site(?:\.[a-f0-9]{10})?\.js"><\/script>/.test(html)) fail("site.610df8d232.js is not loaded");
if (!html.includes('class="skip"')) fail("no skip link");
if (!/<meta name="color-scheme" content="light dark">/.test(html)) fail("no light/dark color-scheme declaration");

// The landing carries the LIGHT N3b mark everywhere: white tile #FFFFFF, ink border and S
// #121214, orange arc #e8590c (canonical: device/console-page/web/src/logo.svg). The dark tile
// belongs to other surfaces, not this page.
const lightTile = '<rect x="1" y="1" width="46" height="46" rx="10" fill="#FFFFFF" stroke="#121214" stroke-width="2"/>';
const inkS = /<path d="M32\.5 17[^"]*" fill="none" stroke="#121214"/;
const orangeArc = /<path d="M27\.5 7\.65[^"]*" fill="none" stroke="#e8590c"/;
const darkTile = /<rect\b[^>]*fill="#121214"[^>]*stroke="#FFFFFF"/;
const brandMarkCount = html.split(lightTile).length - 1;
if (brandMarkCount < 2) fail(`header and footer must carry the light brand tile (found ${brandMarkCount})`);
if (darkTile.test(html)) fail("dark brand tile in the page; the landing uses the light N3b mark");

const faviconRef = html.match(/<link rel="icon" href="(assets\/favicon(?:\.[a-f0-9]{10})?\.svg)" type="image\/svg\+xml">/);
if (!faviconRef) fail("missing SVG favicon link");
else {
  const faviconPath = resolve(publicDir, faviconRef[1]);
  if (!existsSync(faviconPath)) fail(`local asset missing: ${faviconRef[1]}`);
  else {
    const favicon = readFileSync(faviconPath, "utf8");
    if (!/^<svg[\s>]/.test(favicon) || !favicon.includes('viewBox="0 0 48 48"')) fail("favicon is not the 48-square brand SVG");
    if (!favicon.includes(lightTile)) fail("favicon is not the light N3b mark: missing white tile with ink border");
    if (!inkS.test(favicon)) fail("favicon is not the light N3b mark: missing ink S path");
    if (!orangeArc.test(favicon)) fail("favicon is not the light N3b mark: missing orange sun arc");
    if (darkTile.test(favicon)) fail("favicon is the dark tile; the landing uses the light N3b mark");
  }
}

/* ---------- 5. no placeholders ---------- */

const htmlLower = html.toLowerCase();
for (const bad of ["Lorem ipsum", "TODO", "FIXME", "xxx", "PLACEHOLDER", "<version>"]) {
  if (htmlLower.includes(bad.toLowerCase())) fail(`placeholder text in the page: ${bad}`);
}

/* ---------- 5b. the measured interactions and states ---------- */

for (const id of ["art-installer", "art-doc", "art-sums", "hero-shot", "dl-installer-meta", "release-status"]) {
  if (!html.includes(`id="${id}"`)) fail(`missing measured node: #${id}`);
}
if (!/id="hero-shot"[^>]*\balt="[^"]{20,}"/.test(html)) fail("the hero preview must carry a descriptive alt");
if (!/id="activity-shot"[^>]*\bloading="lazy"/.test(html)) fail("the activity capture must be lazy-loaded");
if (!/id="release-status"[^>]*data-state="pending"/.test(html)) fail("the no-JS status must use the pending state");

/* ---------- 5c. the retired public console ---------- */

// console.saisi.online and its operator page are retired; the landing is distribution and
// product copy only, so it must never send a reader to a console or promise one.
if (htmlLower.includes("console.saisi.online")) fail("retired console reference in the page: console.saisi.online");

/* ---------- 6. contrast, measured the way the page's tokens define it ---------- */

const css = readAsset("site", "css");
function varsFrom(block) {
  const vars = {};
  for (const m of block.matchAll(/--([a-z0-9-]+):\s*(#[0-9a-fA-F]{3,8})\s*;/g)) vars[m[1]] = m[2];
  return vars;
}
const rootBlock = (css.match(/:root\s*\{([\s\S]*?)\}/) || [])[1] || "";
const darkMatch = css.match(/@media\s*\(prefers-color-scheme:\s*dark\)\s*\{\s*:root\s*\{([\s\S]*?)\}\s*\}/);
const darkBlock = darkMatch ? darkMatch[1] : "";
if (!darkMatch) fail("no dark tokens under @media (prefers-color-scheme: dark)");
const lightVars = varsFrom(rootBlock);
const darkVars = varsFrom(darkBlock);

function channel(v) {
  v /= 255;
  return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
}
function luminance(hex) {
  const h = hex.replace("#", "");
  const full = h.length === 3 ? h.split("").map((c) => c + c).join("") : h;
  const r = parseInt(full.slice(0, 2), 16), g = parseInt(full.slice(2, 4), 16), b = parseInt(full.slice(4, 6), 16);
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}
function contrast(a, b) {
  const la = luminance(a), lb = luminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

// Every pair below is rendered by the current page, in both themes.
const pairs = [
  ["ink", "paper", "body copy"],
  ["muted", "paper", "secondary copy"],
  ["faint", "paper", "metadata and section labels"],
  ["accent", "paper", "links and heading accent"],
  ["ink", "card", "surface headings and file names"],
  ["muted", "card", "surface and release descriptions"],
  ["faint", "card", "surface metadata"],
  ["accent", "card", "surface links and secondary controls"],
  ["on-accent", "accent-solid", "primary controls"],
  ["on-accent", "accent-hover", "hovered primary controls"],
  ["danger", "card", "release lookup error"],
  ["code-ink", "ink", "code window text"],
  ["code-muted", "ink", "code window comment"],
];
let measured = 0;
for (const [theme, vars] of [["light", lightVars], ["dark", { ...lightVars, ...darkVars }]]) {
  const hex = (name) => (name.startsWith("#") ? name : vars[name]);
  for (const [fgName, bgName, where] of pairs) {
    const fg = hex(fgName), bg = hex(bgName);
    if (!fg || !bg) { fail(`contrast pair names a missing token: ${fgName} on ${bgName} (${theme})`); continue; }
    const r = contrast(fg, bg);
    measured++;
    if (r < 4.5) fail(`contrast ${r.toFixed(2)}:1 < 4.5 for ${where} (${fg} on ${bg}, ${theme})`);
  }
}

/* ---------- 6b. non-text contrast: control boundaries and focus need 3:1 ---------- */

function ruleBody(selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = css.match(new RegExp(`(?:^|\\n)\\s*${escaped}\\s*\\{([^}]*)\\}`));
  return match ? match[1] : "";
}
function declaration(block, property) {
  const match = block.match(new RegExp(`(?:^|;)\\s*${property}\\s*:\\s*([^;]+);`));
  return match ? match[1].trim() : "";
}
function colorValue(value, vars) {
  if (/^#[0-9a-fA-F]{3,8}$/.test(value)) return value;
  const match = value.match(/var\(--([a-z0-9-]+)\)/);
  return match ? vars[match[1]] : "";
}

// The language control's only affordance is its border, so that border is measured as rendered.
const langBorder = declaration(ruleBody(".lang"), "border");
const darkAll = { ...lightVars, ...darkVars };
const nonTextPairs = [
  [colorValue(langBorder, lightVars), lightVars.card, "language control boundary", "light"],
  [colorValue(langBorder, darkAll), darkVars.card, "language control boundary", "dark"],
  [lightVars.accent, lightVars.paper, "focus indicator", "light"],
  [darkVars.accent, darkVars.paper, "focus indicator", "dark"],
];
let nonTextMeasured = 0;
for (const [fg, bg, where, theme] of nonTextPairs) {
  if (!fg || !bg) { fail(`non-text pair names a missing colour: ${where} (${theme})`); continue; }
  const r = contrast(fg, bg);
  nonTextMeasured++;
  if (r < 3) fail(`non-text contrast ${r.toFixed(2)}:1 < 3 for ${where} (${fg} on ${bg}, ${theme})`);
}

/* ---------- 7. the social card ---------- */

for (const prop of ["og:title", "og:description", "og:url"]) {
  if (!html.includes(`property="${prop}"`)) fail(`missing ${prop}`);
}
const ogPath = pickAsset("og", "png");
if (ogPath) {
  const ogName = ogPath.split("/").pop();
  const ogImage = html.match(/property="og:image" content="([^"]+)"/);
  if (!ogImage) fail("missing og:image");
  else if (!ogImage[1].endsWith(`/assets/${ogName}`)) fail(`og:image does not point at the current social card assets/${ogName}`);
  const twitter = html.match(/name="twitter:image" content="([^"]+)"/);
  if (!twitter) fail("missing twitter:image");
  else if (!twitter[1].endsWith(`/assets/${ogName}`)) fail(`twitter:image does not point at the current social card assets/${ogName}`);
  const png = readFileSync(ogPath);
  const isPng = png.length > 24 && png.toString("ascii", 1, 4) === "PNG";
  const w = png.readUInt32BE(16), h = png.readUInt32BE(20);
  if (!isPng) fail(`assets/${ogName} is not a PNG`);
  else if (w !== 1200 || h !== 630) fail(`assets/${ogName} is ${w}x${h}, expected 1200x630`);
}

/* ---------- report ---------- */

if (failures.length) {
  console.error(`landing: ${failures.length} problem(s)`);
  for (const f of failures) console.error("  FAIL " + f);
  process.exit(1);
}
console.log(`landing: ok — ${used.size} strings in two languages, ${ids.size} ids, all anchors and assets resolve, ${measured} contrast pairs >= 4.5:1 in light and dark, ${nonTextMeasured} non-text pairs >= 3:1`);
