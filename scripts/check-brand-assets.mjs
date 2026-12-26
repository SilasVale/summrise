#!/usr/bin/env node
// THE BRAND-ASSET GATE.
//
// One approved mark — the LIGHT N3b mark: a white (#FFFFFF) rounded tile with an ink (#121214)
// border and squared S, and the orange (#e8590c) sun arc — ships in the landing favicon, the
// landing social card, the desktop shell icons, the installer icon and the embedded page rasters.
// The dark ink tile, the legacy orange sunrise and the terracotta S are retired. This gate
// decodes the committed assets with Node builtins only (no dependencies, no browser), so a stock
// Electron icon, an old sunrise render, a dark tile, a wrong-size ICO entry or a stale
// fingerprinted favicon/OG reference fails before any build.
//
//   node scripts/check-brand-assets.mjs [--root <dir>] [--verbose]
//
// What it proves:
//   1. `device/desktop-electron/icon.ico` is a 7-entry 16..256 PNG icon and every entry carries
//      the light mark (white-dominant tile, ink border/S, orange arc, transparent corners); the
//      256px entry and `icon.png` carry the canonical geometry samples and are byte-identical;
//   2. `device/installer/assets/summrise.ico` carries the 9 sizes 16,20,24,32,40,48,64,128,256;
//      every entry is the light mark and its 16..256 entries are byte-identical to desktop's;
//   3. `device/console-page/assets/icon-16.png`, `icon-32.png` and `icon.png` (128px) are the
//      light mark and byte-identical to the matching ICO entries; the canonical
//      `device/console-page/web/src/logo.svg` is the light vector (white tile, ink S, orange arc);
//   4. `landing/public/index.html` links exactly one fingerprinted `favicon.<10hex>.svg`; its
//      content hash matches its name and `manifest.json`, and the SVG carries the light mark;
//   5. the single fingerprinted `og.<10hex>.png` is the 1200x630 social card referenced by the
//      `og:image` and `twitter:image` metas, its hash matches its name and `manifest.json`, it
//      carries the light-mark ink and orange accent, and no legacy sunrise/terracotta palette;
//   6. `landing/public/assets/manifest.json` content-addresses every fingerprinted asset: each
//      entry exists with a hash matching its bytes and no stale old-name file is left behind;
//   7. every other PNG/ICO/SVG in the landing, installer, page and desktop asset directories is
//      free of the retired sunrise/terracotta palette, and the landing page and OG source carry
//      no dark tile or retired palette. The linked fingerprinted hero design-preview capture
//      (`local-page-preview.<10hex>.png`) is a screenshot of the product and is exempt from the
//      pixel scan (it is still content-addressed and linked); a stray PNG beside it is scanned.
//
// Hashes are computed from the bytes on disk — the gate never pins a pending filename. The
// landing `check.mjs` owns the page's copy/contrast/link rules; `icon-facts.test.mjs` owns the
// desktop wiring assertions. This gate is the cross-tree brand fact.
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { inflateSync } from "node:zlib";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));

const INK = [18, 18, 20];
const WHITE = [255, 255, 255];
const ORANGE = [232, 89, 12];

// Retired palette: the old sunrise mark's gradient / glow / sun disc / sheen and dominant
// oranges (device/desktop-electron/test/icon-facts.test.mjs), plus the old terracotta S.
const LEGACY_PALETTE = [
  { hex: "#ed7b06", rgb: [237, 123, 6], name: "legacy sunrise orange" },
  { hex: "#dd550b", rgb: [221, 85, 11], name: "legacy sunrise orange" },
  { hex: "#f59f00", rgb: [245, 159, 0], name: "legacy sunrise gradient" },
  { hex: "#ffe8a3", rgb: [255, 232, 163], name: "legacy sunrise glow" },
  { hex: "#fff8e1", rgb: [255, 248, 225], name: "legacy sunrise sun disc" },
  { hex: "#7c2d12", rgb: [124, 45, 18], name: "legacy sunrise sheen" },
  { hex: "#b4451f", rgb: [180, 69, 31], name: "legacy terracotta" }
];

const DESKTOP_ICO = "device/desktop-electron/icon.ico";
const DESKTOP_PNG = "device/desktop-electron/icon.png";
const INSTALLER_ICO = "device/installer/assets/summrise.ico";
const LOGO_SVG = "device/console-page/web/src/logo.svg";
const LANDING_DIR = "landing/public";
const LANDING_ASSETS = "landing/public/assets";
const LANDING_OG_SOURCE = "landing/og.html";
const DESKTOP_ICO_SIZES = [16, 24, 32, 48, 64, 128, 256];
const INSTALLER_ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256];
const PAGE_RASTERS = [
  ["device/console-page/assets/icon-16.png", 16],
  ["device/console-page/assets/icon-32.png", 32],
  ["device/console-page/assets/icon.png", 128]
];

// The canonical 48-square tile: white ground, ink border, rounded corners.
const LIGHT_TILE_GEOMETRY = {
  x: "1",
  y: "1",
  width: "46",
  height: "46",
  rx: "10",
  "stroke-width": "2"
};

class BrandError extends Error {
  constructor(message) {
    super(message);
    this.name = "BrandError";
  }
}

function posix(path) {
  return path.split(sep).join("/");
}

function hash10(buffer) {
  return createHash("sha256").update(buffer).digest("hex").slice(0, 10);
}

function sha256(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

function readAsset(root, rel) {
  const path = join(root, rel);
  if (!existsSync(path)) throw new BrandError(`missing required asset: ${rel}`);
  return readFileSync(path);
}

/** Minimal PNG decoder: 8-bit, non-interlaced RGB/RGBA — the only kinds the brand assets use. */
function decodePng(buffer, label = "PNG") {
  if (buffer.length < 33 || buffer.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a") {
    throw new BrandError(`${label} is not a PNG (bad signature)`);
  }
  let pos = 8;
  let width = 0;
  let height = 0;
  let colorType = -1;
  let bitDepth = 0;
  let interlace = 0;
  const idat = [];
  let sawIhdr = false;
  let sawIend = false;
  while (pos + 12 <= buffer.length) {
    const length = buffer.readUInt32BE(pos);
    const type = buffer.toString("latin1", pos + 4, pos + 8);
    const dataStart = pos + 8;
    if (dataStart + length + 4 > buffer.length) throw new BrandError(`${label} has a truncated ${type} chunk`);
    const chunk = buffer.subarray(dataStart, dataStart + length);
    pos = dataStart + length + 4;
    if (type === "IHDR") {
      if (length !== 13) throw new BrandError(`${label} has a malformed IHDR`);
      width = chunk.readUInt32BE(0);
      height = chunk.readUInt32BE(4);
      bitDepth = chunk[8];
      colorType = chunk[9];
      interlace = chunk[12];
      sawIhdr = true;
    } else if (type === "IDAT") {
      idat.push(chunk);
    } else if (type === "IEND") {
      sawIend = true;
      break;
    }
  }
  if (!sawIhdr || !sawIend || idat.length === 0) throw new BrandError(`${label} is not a complete PNG`);
  if (bitDepth !== 8 || interlace !== 0) {
    throw new BrandError(`${label} must be 8-bit non-interlaced (got bit depth ${bitDepth}, interlace ${interlace})`);
  }
  const channels = colorType === 6 ? 4 : colorType === 2 ? 3 : 0;
  if (channels === 0) throw new BrandError(`${label} must be RGB or RGBA (color type ${colorType})`);
  if (width === 0 || height === 0) throw new BrandError(`${label} has zero dimensions`);

  let raw;
  try {
    raw = inflateSync(Buffer.concat(idat));
  } catch {
    throw new BrandError(`${label} has an undecodable IDAT stream`);
  }
  const stride = width * channels;
  if (raw.length < height * (stride + 1)) throw new BrandError(`${label} has too few pixel bytes`);
  const data = Buffer.alloc(height * stride);
  let at = 0;
  let previous = Buffer.alloc(stride);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[at];
    at += 1;
    const line = Buffer.from(raw.subarray(at, at + stride));
    at += stride;
    for (let x = 0; x < stride; x += 1) {
      const left = x >= channels ? line[x - channels] : 0;
      const above = previous[x];
      const aboveLeft = x >= channels ? previous[x - channels] : 0;
      let value = line[x];
      if (filter === 1) value = (value + left) & 255;
      else if (filter === 2) value = (value + above) & 255;
      else if (filter === 3) value = (value + ((left + above) >> 1)) & 255;
      else if (filter === 4) {
        const p = left + above - aboveLeft;
        const pa = Math.abs(p - left);
        const pb = Math.abs(p - above);
        const pc = Math.abs(p - aboveLeft);
        value = (value + (pa <= pb && pa <= pc ? left : pb <= pc ? above : aboveLeft)) & 255;
      } else if (filter !== 0) {
        throw new BrandError(`${label} uses unknown PNG filter ${filter} on row ${y}`);
      }
      line[x] = value;
    }
    line.copy(data, y * stride);
    previous = line;
  }
  return { width, height, channels, colorType, data };
}

function pixelAt(png, x, y) {
  const at = (y * png.width + x) * png.channels;
  return [
    png.data[at],
    png.data[at + 1],
    png.data[at + 2],
    png.channels === 4 ? png.data[at + 3] : 255
  ];
}

function rgba([r, g, b, a]) {
  return `rgba(${r},${g},${b},${a})`;
}

/** Count light-mark colours and every retired-palette pixel in a decoded PNG. */
function countMarkColors(png) {
  const counts = {
    ink: 0,
    white: 0,
    orange: 0,
    transparent: 0,
    opaque: 0,
    legacy: new Map()
  };
  const { width, height, channels, data } = png;
  for (let p = 0; p < width * height; p += 1) {
    const at = p * channels;
    const r = data[at];
    const g = data[at + 1];
    const b = data[at + 2];
    const a = channels === 4 ? data[at + 3] : 255;
    if (a === 0) {
      counts.transparent += 1;
      continue;
    }
    counts.opaque += 1;
    if (r === INK[0] && g === INK[1] && b === INK[2]) counts.ink += 1;
    else if (r === WHITE[0] && g === WHITE[1] && b === WHITE[2]) counts.white += 1;
    else if (r === ORANGE[0] && g === ORANGE[1] && b === ORANGE[2]) counts.orange += 1;
    for (const legacy of LEGACY_PALETTE) {
      if (r === legacy.rgb[0] && g === legacy.rgb[1] && b === legacy.rgb[2]) {
        counts.legacy.set(legacy.hex, (counts.legacy.get(legacy.hex) ?? 0) + 1);
      }
    }
  }
  return counts;
}

function legacyHexCounts(rgbCounts) {
  return LEGACY_PALETTE.filter((legacy) => (rgbCounts.legacy.get(legacy.hex) ?? 0) > 0).map((legacy) => ({
    hex: legacy.hex,
    name: legacy.name,
    count: rgbCounts.legacy.get(legacy.hex)
  }));
}

function legacySuffix(legacy) {
  return legacy.map((item) => `${item.hex} ${item.name} (${item.count} px)`).join(", ");
}

/** Problems with a light-mark raster. `requireOrange` is false only for the 16px icon. */
function markProblems(png, { requireOrange = true } = {}) {
  const counts = countMarkColors(png);
  const problems = [];
  if (counts.white === 0) problems.push("no white (#FFFFFF) tile pixels");
  if (counts.ink === 0) problems.push("no ink (#121214) border/S pixels");
  if (requireOrange && counts.orange === 0) problems.push("no orange (#e8590c) sun-arc pixels");
  if (counts.transparent === 0) problems.push("no transparent rounded corners");
  if (counts.ink > 0 && counts.white <= counts.ink) {
    problems.push(`dark-tile or ink-dominant mark (white ${counts.white} <= ink ${counts.ink})`);
  }
  for (const item of legacyHexCounts(counts)) {
    problems.push(`legacy ${item.name} ${item.hex} present (${item.count} px)`);
  }
  return problems;
}

/**
 * Canonical geometry samples for the approved rasters at the two sizes where the mark is large
 * enough to sample exactly (the 256px shell icon and the 128px page/ICO entry): the white tile
 * ground, the ink S and border, and the orange arc over the top terminal. A dark tile or an old
 * sunrise render fails these first.
 */
function checkGeometry(png, rel, fail) {
  if (png.width === 256 && png.height === 256) {
    const samples = [
      [[40, 128], WHITE, "white tile ground #FFFFFF"],
      [[128, 104], INK, "ink squared S #121214"],
      [[128, 8], INK, "ink tile border #121214"]
    ];
    for (const [[x, y], want, why] of samples) {
      const got = pixelAt(png, x, y);
      if (got[0] !== want[0] || got[1] !== want[1] || got[2] !== want[2] || got[3] !== 255) {
        fail(rel, `geometry sample (${x},${y}) is ${rgba(got)}, expected ${why}`);
      }
    }
    let arcOrange = 0;
    for (let y = 45; y < 80; y += 1) {
      for (let x = 140; x < 200; x += 1) {
        const [r, g, b] = pixelAt(png, x, y);
        if (r === ORANGE[0] && g === ORANGE[1] && b === ORANGE[2]) arcOrange += 1;
      }
    }
    if (arcOrange < 200) {
      fail(rel, `sun arc over the top terminal is not orange #e8590c (found ${arcOrange} px, expected >= 200)`);
    }
    const counts = countMarkColors(png);
    if (counts.white < 30000) fail(rel, `white tile is not dominant: ${counts.white} px (expected >= 30000)`);
    if (counts.ink < 12000) fail(rel, `ink border + S is too small: ${counts.ink} px (expected >= 12000)`);
    if (counts.orange < 1000) fail(rel, `orange arc is too small: ${counts.orange} px (expected >= 1000)`);
    if (counts.transparent < 1000) {
      fail(rel, `rounded tile has too few transparent corner pixels: ${counts.transparent} (expected >= 1000)`);
    }
  } else if (png.width === 128 && png.height === 128) {
    const samples = [
      [[20, 64], WHITE, "white tile ground #FFFFFF"],
      [[64, 52], INK, "ink squared S #121214"],
      [[64, 4], INK, "ink tile border #121214"]
    ];
    for (const [[x, y], want, why] of samples) {
      const got = pixelAt(png, x, y);
      if (got[0] !== want[0] || got[1] !== want[1] || got[2] !== want[2] || got[3] !== 255) {
        fail(rel, `geometry sample (${x},${y}) is ${rgba(got)}, expected ${why}`);
      }
    }
    let arcOrange = 0;
    for (let y = 22; y < 40; y += 1) {
      for (let x = 70; x < 100; x += 1) {
        const [r, g, b] = pixelAt(png, x, y);
        if (r === ORANGE[0] && g === ORANGE[1] && b === ORANGE[2]) arcOrange += 1;
      }
    }
    if (arcOrange < 50) {
      fail(rel, `sun arc over the top terminal is not orange #e8590c (found ${arcOrange} px, expected >= 50)`);
    }
  }
}

/** Parse an ICO directory (header + 16-byte entries + PNG blobs). */
function parseIco(buffer, label) {
  if (buffer.length < 6) throw new BrandError(`${label} is too short to be an ICO`);
  if (buffer.readUInt16LE(0) !== 0 || buffer.readUInt16LE(2) !== 1) {
    throw new BrandError(`${label} is not an ICO (bad reserved/type header)`);
  }
  const count = buffer.readUInt16LE(4);
  if (count < 1 || 6 + count * 16 > buffer.length) {
    throw new BrandError(`${label} has an invalid ICO directory (${count} entries)`);
  }
  const entries = [];
  for (let i = 0; i < count; i += 1) {
    const at = 6 + i * 16;
    const width = buffer[at] === 0 ? 256 : buffer[at];
    const height = buffer[at + 1] === 0 ? 256 : buffer[at + 1];
    const bitCount = buffer.readUInt16LE(at + 6);
    const bytes = buffer.readUInt32LE(at + 8);
    const offset = buffer.readUInt32LE(at + 12);
    if (bytes === 0 || offset + bytes > buffer.length) {
      throw new BrandError(`${label} ${width}x${height} entry points outside the file`);
    }
    entries.push({ width, height, bitCount, bytes, offset, blob: buffer.subarray(offset, offset + bytes) });
  }
  return entries;
}

function checkIcoFamily(root, rel, sizes, fail) {
  let entries;
  try {
    entries = parseIco(readAsset(root, rel), rel);
  } catch (error) {
    fail(rel, error.message);
    return null;
  }
  const actual = entries.map((entry) => entry.width);
  const missing = sizes.filter((size) => !actual.includes(size));
  const extra = actual.filter((size) => !sizes.includes(size));
  if (missing.length > 0) fail(rel, `ICO is missing required size(s): ${missing.join(", ")}`);
  if (extra.length > 0) fail(rel, `ICO has unexpected size(s): ${extra.join(", ")}`);
  if (missing.length === 0 && extra.length === 0 && actual.join(",") !== sizes.join(",")) {
    fail(rel, `ICO entries must ascend through ${sizes.join(",")} (found ${actual.join(",")})`);
  }
  const seenOffsets = new Set();
  const seenSizes = new Set();
  const bySize = new Map();
  for (const entry of entries) {
    const label = `${rel} ${entry.width}x${entry.height}`;
    if (seenSizes.has(entry.width)) fail(rel, `${entry.width}px size appears more than once`);
    seenSizes.add(entry.width);
    if (entry.width !== entry.height) fail(rel, `${entry.width}x${entry.height} entry is not square`);
    if (seenOffsets.has(entry.offset)) fail(rel, `${entry.width}x${entry.height} shares an offset with another entry`);
    seenOffsets.add(entry.offset);
    if (entry.bitCount !== 32) fail(rel, `${entry.width}x${entry.height} entry is ${entry.bitCount}-bit, expected 32-bit`);
    if (entry.blob.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a") {
      fail(rel, `${entry.width}x${entry.height} entry is not a PNG-compressed ICO image`);
      continue;
    }
    let png;
    try {
      png = decodePng(entry.blob, label);
    } catch (error) {
      fail(rel, `${entry.width}x${entry.height} entry: ${error.message}`);
      continue;
    }
    if (png.width !== entry.width || png.height !== entry.height) {
      fail(rel, `${entry.width}x${entry.height} entry decodes to ${png.width}x${png.height}`);
    }
    for (const problem of markProblems(png, { requireOrange: entry.width >= 20 })) {
      fail(rel, `${entry.width}x${entry.height} entry: ${problem}`);
    }
    bySize.set(entry.width, entry);
  }
  return bySize;
}

/** Attribute lookup on one SVG/HTML tag, case-insensitive on the name. */
function attr(tag, name) {
  const match = tag.match(new RegExp(`\\b${name}\\s*=\\s*["']([^"']*)["']`, "i"));
  return match ? match[1] : null;
}

function rectTags(text) {
  return [...text.matchAll(/<rect\b[^>]*>/gi)].map((match) => match[0]);
}

function pathTags(text) {
  return [...text.matchAll(/<path\b[^>]*>/gi)].map((match) => match[0]);
}

function isLightTileRect(rect) {
  return (attr(rect, "fill") || "").toLowerCase() === "#ffffff" && (attr(rect, "stroke") || "").toLowerCase() === "#121214";
}

function isDarkTileRect(rect) {
  return (
    (attr(rect, "fill") || "").toLowerCase() === "#121214" &&
    (attr(rect, "stroke") || "").toLowerCase() === "#ffffff"
  );
}

function legacyHexInText(text) {
  const lower = text.toLowerCase();
  return LEGACY_PALETTE.filter((legacy) => lower.includes(legacy.hex));
}

/** The favicon/logo SVG: 48-square, light tile + ink squared S + orange sun arc, no dark tile. */
function checkMarkSvg(svg, rel, fail) {
  if (!/<svg[\s>]/i.test(svg) || !/viewBox=["']0 0 48 48["']/i.test(svg)) {
    fail(rel, 'not the 48-square brand SVG (missing <svg> or viewBox="0 0 48 48")');
  }
  const rects = rectTags(svg);
  const tile = rects.find(isLightTileRect);
  if (!tile) {
    fail(rel, "missing the light tile: white #FFFFFF rectangle with ink #121214 border");
  } else {
    for (const [name, want] of Object.entries(LIGHT_TILE_GEOMETRY)) {
      const got = attr(tile, name);
      if (got !== want) {
        fail(rel, `light tile ${name} is ${got ?? "missing"}, expected ${want} (canonical 48-square geometry)`);
      }
    }
  }
  if (rects.some(isDarkTileRect) || rects.some((rect) => (attr(rect, "fill") || "").toLowerCase() === "#121214")) {
    fail(rel, "dark #121214 tile present: the approved mark is the light white tile");
  }
  const paths = pathTags(svg);
  const sPath = paths.find((path) => /d=["']M32\.5 17 H20/.test(path));
  if (!sPath) fail(rel, "missing the approved squared-S path (M32.5 17 H20)");
  else {
    if ((attr(sPath, "stroke") || "").toLowerCase() !== "#121214") fail(rel, "squared-S path must be ink #121214");
    if ((attr(sPath, "fill") || "").toLowerCase() !== "none") fail(rel, 'squared-S path must be fill="none"');
  }
  const arcPath = paths.find((path) => /d=["']M27\.5 7\.65 A5 5 0 0 1 37\.5 7\.65/.test(path));
  if (!arcPath) fail(rel, "missing the approved sun-arc path (M27.5 7.65 A5 5 0 0 1 37.5 7.65)");
  else {
    if ((attr(arcPath, "stroke") || "").toLowerCase() !== "#e8590c") fail(rel, "sun-arc path must be orange #e8590c");
    if ((attr(arcPath, "fill") || "").toLowerCase() !== "none") fail(rel, 'sun-arc path must be fill="none"');
  }
  for (const legacy of legacyHexInText(svg)) {
    fail(rel, `legacy ${legacy.name} ${legacy.hex} present`);
  }
}

/** Landing page/OG source: light tile present, no dark tile, no retired palette hex. */
function checkLandingMarkup(root, fail) {
  const sources = [
    { rel: `${LANDING_DIR}/index.html`, minTiles: 2, label: "page" },
    { rel: LANDING_OG_SOURCE, minTiles: 1, label: "OG source" }
  ];
  for (const source of sources) {
    let text;
    try {
      text = readFileSync(join(root, source.rel), "utf8");
    } catch {
      fail(source.rel, `missing required ${source.label}`);
      continue;
    }
    const rects = rectTags(text);
    const tiles = rects.filter(isLightTileRect).length;
    if (tiles < source.minTiles) {
      fail(source.rel, `expected at least ${source.minTiles} light brand tile(s) (white tile, ink border), found ${tiles}`);
    }
    if (rects.some(isDarkTileRect)) {
      fail(source.rel, "dark #121214 tile present: the landing uses the light mark only");
    }
    for (const legacy of legacyHexInText(text)) {
      fail(source.rel, `legacy ${legacy.name} ${legacy.hex} present`);
    }
  }
}

/** Fail on any legacy palette (or dark tile) in a PNG/ICO/SVG directly under `relDir`. */
function scanLegacyImages(root, relDir, handled, fail) {
  const dir = join(root, relDir);
  if (!existsSync(dir)) return;
  for (const name of readdirSync(dir).sort()) {
    const rel = `${relDir}/${name}`;
    if (handled.has(rel)) continue;
    let info;
    try {
      info = statSync(join(root, rel));
    } catch {
      continue;
    }
    if (!info.isFile()) continue;
    const lower = name.toLowerCase();
    try {
      if (lower.endsWith(".png")) {
        const png = decodePng(readAsset(root, rel), rel);
        const legacy = legacyHexCounts(countMarkColors(png));
        if (legacy.length > 0) fail(rel, `legacy sunrise/terracotta pixels present: ${legacySuffix(legacy)}`);
      } else if (lower.endsWith(".ico")) {
        for (const entry of parseIco(readAsset(root, rel), rel)) {
          if (entry.blob.subarray(0, 8).toString("hex") !== "89504e470d0a1a0a") continue;
          const legacy = legacyHexCounts(countMarkColors(decodePng(entry.blob, `${rel} ${entry.width}px`)));
          if (legacy.length > 0) {
            fail(rel, `${entry.width}x${entry.height} entry carries legacy sunrise/terracotta pixels: ${legacySuffix(legacy)}`);
          }
        }
      } else if (lower.endsWith(".svg")) {
        const text = readAsset(root, rel).toString("utf8");
        for (const legacy of legacyHexInText(text)) {
          fail(rel, `legacy ${legacy.name} ${legacy.hex} present`);
        }
        if (rectTags(text).some(isDarkTileRect)) {
          fail(rel, "dark #121214 tile present: the approved mark is the light tile");
        }
      }
    } catch (error) {
      fail(rel, error.message);
    }
  }
}

/**
 * `manifest.json` content-addresses every fingerprinted asset: each base name maps to
 * `<base>.<10hex>.<ext>`, the bytes at that name hash to the embedded hex, and no fingerprinted
 * file in `assets/` is unlisted (so an old-name favicon/OG cannot linger beside the new one).
 */
function checkManifest(root, manifestRel, manifest, assetNames, fail) {
  if (!manifest) return;
  const read = (rel) => readAsset(root, rel);
  const targets = new Map();
  for (const [base, target] of Object.entries(manifest)) {
    const dot = base.lastIndexOf(".");
    if (dot <= 0) {
      fail(manifestRel, `${JSON.stringify(base)} is not a base name with an extension`);
      continue;
    }
    if (typeof target !== "string" || target.length === 0) {
      fail(manifestRel, `${base} maps to ${JSON.stringify(target)}`);
      continue;
    }
    const stem = base.slice(0, dot);
    const ext = base.slice(dot);
    const escape = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    if (!new RegExp(`^${escape(stem)}\\.[0-9a-f]{10}${escape(ext)}$`).test(target)) {
      fail(manifestRel, `${base} maps to ${JSON.stringify(target)}, expected ${stem}.<10hex>${ext}`);
      continue;
    }
    if (!assetNames.includes(target)) {
      fail(manifestRel, `${base} maps to missing asset ${target}`);
      continue;
    }
    if (targets.has(target)) {
      fail(manifestRel, `${target} is mapped by both ${targets.get(target)} and ${base}`);
    }
    targets.set(target, base);
    const actual = hash10(read(`${LANDING_ASSETS}/${target}`));
    const expected = target.slice(stem.length + 1, target.length - ext.length);
    if (actual !== expected) {
      fail(`${LANDING_ASSETS}/${target}`, `content hash ${actual} does not match its fingerprinted name (${expected}) — re-run landing/fingerprint.mjs`);
    }
  }
  for (const name of assetNames) {
    if (name === "manifest.json") continue;
    if (!/\.(?:css|js|png|webp|svg)$/.test(name)) continue;
    if (!targets.has(name)) {
      fail(`${LANDING_ASSETS}/${name}`, "is not listed in manifest.json — re-run landing/fingerprint.mjs");
    }
  }
}

/**
 * Verify the approved light brand mark, sizes, hashes and references across the shipping trees.
 *
 * @param {{root?: string}} [options]
 * @returns {{root: string, assetsChecked: string[], failures: Array<{path: string, message: string}>}}
 */
export function checkBrandAssets({ root = repoRoot } = {}) {
  const resolvedRoot = resolve(root);
  const failures = [];
  const assetsChecked = [];
  const fail = (path, message) => failures.push({ path, message });
  const read = (rel) => readAsset(resolvedRoot, rel);

  /* ---------- 1. desktop Electron icon.ico + icon.png ---------- */

  const desktopIco = checkIcoFamily(resolvedRoot, DESKTOP_ICO, DESKTOP_ICO_SIZES, fail);
  if (desktopIco) assetsChecked.push(DESKTOP_ICO);

  try {
    const bytes = read(DESKTOP_PNG);
    assetsChecked.push(DESKTOP_PNG);
    const png = decodePng(bytes, DESKTOP_PNG);
    if (png.width !== 256 || png.height !== 256) {
      fail(DESKTOP_PNG, `is ${png.width}x${png.height}, expected 256x256`);
    } else {
      for (const problem of markProblems(png)) fail(DESKTOP_PNG, problem);
      checkGeometry(png, DESKTOP_PNG, fail);
    }
    const entry256 = desktopIco?.get(256);
    if (entry256 && sha256(bytes) !== sha256(entry256.blob)) {
      fail(DESKTOP_PNG, `is not byte-identical to the 256px entry of ${DESKTOP_ICO}`);
    }
  } catch (error) {
    fail(DESKTOP_PNG, error.message);
  }

  /* ---------- 2. installer icon: 9 sizes, shared entries match desktop ---------- */

  const installerIco = checkIcoFamily(resolvedRoot, INSTALLER_ICO, INSTALLER_ICO_SIZES, fail);
  if (installerIco) assetsChecked.push(INSTALLER_ICO);
  if (desktopIco && installerIco) {
    for (const size of DESKTOP_ICO_SIZES) {
      const desktopEntry = desktopIco.get(size);
      const installerEntry = installerIco.get(size);
      if (desktopEntry && installerEntry && sha256(desktopEntry.blob) !== sha256(installerEntry.blob)) {
        fail(INSTALLER_ICO, `${size}px entry differs from ${DESKTOP_ICO}'s ${size}px entry`);
      }
    }
  }

  /* ---------- 3. embedded-page rasters + canonical light logo source ---------- */

  for (const [rel, size] of PAGE_RASTERS) {
    try {
      const bytes = read(rel);
      assetsChecked.push(rel);
      const png = decodePng(bytes, rel);
      if (png.width !== size || png.height !== size) {
        fail(rel, `is ${png.width}x${png.height}, expected ${size}x${size}`);
      } else {
        for (const problem of markProblems(png, { requireOrange: size >= 20 })) fail(rel, problem);
        checkGeometry(png, rel, fail);
      }
      const entry = desktopIco?.get(size);
      if (entry && sha256(bytes) !== sha256(entry.blob)) {
        fail(rel, `is not byte-identical to the ${size}px entry of ${DESKTOP_ICO}`);
      }
    } catch (error) {
      fail(rel, error.message);
    }
  }

  try {
    const svg = read(LOGO_SVG).toString("utf8");
    assetsChecked.push(LOGO_SVG);
    checkMarkSvg(svg, LOGO_SVG, fail);
  } catch (error) {
    fail(LOGO_SVG, error.message);
  }

  /* ---------- 4. landing page/OG source, favicon link, manifest and assets ---------- */

  checkLandingMarkup(resolvedRoot, fail);

  let html = "";
  try {
    html = read(`${LANDING_DIR}/index.html`).toString("utf8");
  } catch (error) {
    fail(`${LANDING_DIR}/index.html`, error.message);
  }
  let manifest = null;
  const manifestRel = `${LANDING_ASSETS}/manifest.json`;
  try {
    manifest = JSON.parse(read(manifestRel).toString("utf8"));
    if (manifest === null || typeof manifest !== "object" || Array.isArray(manifest)) {
      throw new BrandError("manifest must be a JSON object");
    }
  } catch (error) {
    manifest = null;
    fail(manifestRel, error instanceof BrandError ? error.message : `invalid JSON: ${error.message}`);
  }

  const assetNames = existsSync(join(resolvedRoot, LANDING_ASSETS))
    ? readdirSync(join(resolvedRoot, LANDING_ASSETS)).sort()
    : [];
  checkManifest(resolvedRoot, manifestRel, manifest, assetNames, fail);

  const iconLinks = [...html.matchAll(/<link\b[^>]*\brel=["']icon["'][^>]*>/gi)].map((match) => match[0]);
  if (iconLinks.length !== 1) {
    fail(`${LANDING_DIR}/index.html`, `expected exactly one <link rel="icon">, found ${iconLinks.length}`);
  }
  let faviconHref = "";
  if (iconLinks.length === 1) {
    const link = iconLinks[0];
    const hrefMatch = link.match(/\bhref=["']([^"']+)["']/i);
    faviconHref = hrefMatch ? hrefMatch[1] : "";
    if (!/^assets\/favicon\.[0-9a-f]{10}\.svg$/.test(faviconHref)) {
      fail(
        `${LANDING_DIR}/index.html`,
        `favicon link must point at assets/favicon.<10hex>.svg (found ${faviconHref || "none"})`
      );
    }
    if (!/\btype=["']image\/svg\+xml["']/i.test(link)) {
      fail(`${LANDING_DIR}/index.html`, 'favicon link is missing type="image/svg+xml"');
    }
  }
  const faviconFiles = assetNames.filter((name) => /^favicon.*\.svg$/.test(name));
  if (faviconFiles.length !== 1) {
    fail(
      LANDING_ASSETS,
      `expected exactly one favicon*.svg, found ${faviconFiles.length} (${faviconFiles.join(", ") || "none"})`
    );
  }
  const faviconName = faviconFiles.find((name) => name === faviconHref.replace(/^assets\//, "")) ?? faviconFiles[0] ?? "";
  const faviconRel = `${LANDING_ASSETS}/${faviconName}`;
  if (faviconName) {
    try {
      const bytes = read(faviconRel);
      assetsChecked.push(faviconRel);
      const nameMatch = faviconName.match(/^favicon\.([0-9a-f]{10})\.svg$/);
      if (!nameMatch) {
        fail(faviconRel, "favicon filename is not favicon.<10hex>.svg (stale or unhashed)");
      } else if (hash10(bytes) !== nameMatch[1]) {
        fail(
          faviconRel,
          `content hash ${hash10(bytes)} does not match its fingerprinted name (${nameMatch[1]}) — re-run landing/fingerprint.mjs`
        );
      }
      if (faviconHref && faviconHref.replace(/^assets\//, "") !== faviconName) {
        fail(`${LANDING_DIR}/index.html`, `favicon link points at ${faviconHref}, not the only favicon asset assets/${faviconName}`);
      }
      if (manifest && manifest["favicon.svg"] !== faviconName) {
        fail(manifestRel, `favicon.svg maps to ${JSON.stringify(manifest["favicon.svg"])}, expected ${JSON.stringify(faviconName)}`);
      }
      if (manifest && !("favicon.svg" in manifest)) fail(manifestRel, "manifest has no favicon.svg entry");
      checkMarkSvg(bytes.toString("utf8"), faviconRel, fail);
      if (iconLinks.length > 1 || /<link\b[^>]*\brel=["']shortcut icon["']/i.test(html)) {
        fail(`${LANDING_DIR}/index.html`, "multiple icon declarations found");
      }
    } catch (error) {
      fail(faviconRel, error.message);
    }
  }

  /* ---------- 5. landing social card: one hashed OG, 1200x630, light mark, no legacy ---------- */

  const ogFiles = assetNames.filter((name) => /^og.*\.png$/.test(name));
  if (ogFiles.length !== 1) {
    fail(
      LANDING_ASSETS,
      `expected exactly one og*.png social card, found ${ogFiles.length} (${ogFiles.join(", ") || "none"})`
    );
  }
  const ogName = ogFiles[0] ?? "";
  const ogRel = `${LANDING_ASSETS}/${ogName}`;
  if (ogName) {
    try {
      const bytes = read(ogRel);
      assetsChecked.push(ogRel);
      const nameMatch = ogName.match(/^og\.([0-9a-f]{10})\.png$/);
      if (!nameMatch) {
        fail(ogRel, "OG card filename is not og.<10hex>.png (stale or unhashed)");
      } else if (hash10(bytes) !== nameMatch[1]) {
        fail(
          ogRel,
          `content hash ${hash10(bytes)} does not match its fingerprinted name (${nameMatch[1]}) — re-run landing/render-og.sh`
        );
      }
      if (manifest && manifest["og.png"] !== ogName) {
        fail(manifestRel, `og.png maps to ${JSON.stringify(manifest["og.png"])}, expected ${JSON.stringify(ogName)}`);
      }
      if (manifest && !("og.png" in manifest)) fail(manifestRel, "manifest has no og.png entry");

      const ogImage = [...html.matchAll(/<meta\b[^>]*property=["']og:image["'][^>]*>/gi)];
      if (ogImage.length !== 1) {
        fail(`${LANDING_DIR}/index.html`, `expected exactly one og:image meta, found ${ogImage.length}`);
      } else {
        const content = ogImage[0][0].match(/\bcontent=["']([^"']+)["']/i)?.[1] ?? "";
        if (!content.endsWith(`/assets/${ogName}`)) {
          fail(`${LANDING_DIR}/index.html`, `og:image points at ${content || "nothing"}, not the current assets/${ogName}`);
        }
      }
      const twitterImage = [...html.matchAll(/<meta\b[^>]*name=["']twitter:image["'][^>]*>/gi)];
      if (twitterImage.length !== 1) {
        fail(`${LANDING_DIR}/index.html`, `expected exactly one twitter:image meta, found ${twitterImage.length}`);
      } else {
        const content = twitterImage[0][0].match(/\bcontent=["']([^"']+)["']/i)?.[1] ?? "";
        if (!content.endsWith(`/assets/${ogName}`)) {
          fail(`${LANDING_DIR}/index.html`, `twitter:image points at ${content || "nothing"}, not the current assets/${ogName}`);
        }
      }
      for (const [name, expected] of [
        ["og:image:width", "1200"],
        ["og:image:height", "630"]
      ]) {
        const meta = html.match(new RegExp(`<meta\\b[^>]*property=["']${name}["'][^>]*>`, "i"));
        const content = meta ? meta[0].match(/\bcontent=["']([^"']+)["']/i)?.[1] : "";
        if (content !== expected) fail(`${LANDING_DIR}/index.html`, `${name} must be ${expected} (found ${content || "missing"})`);
      }

      const png = decodePng(bytes, ogRel);
      if (png.width !== 1200 || png.height !== 630) {
        fail(ogRel, `is ${png.width}x${png.height}, expected 1200x630`);
      } else {
        const counts = countMarkColors(png);
        if (counts.white === 0) fail(ogRel, "carries no white (#FFFFFF) card pixels");
        if (counts.ink === 0) {
          fail(ogRel, "carries no ink (#121214) pixels: the light mark and card ink are missing or stale — re-run landing/render-og.sh");
        }
        if (counts.orange === 0) fail(ogRel, "carries no orange (#e8590c) brand accent");
        for (const item of legacyHexCounts(counts)) {
          fail(ogRel, `carries legacy ${item.name} ${item.hex} pixels (${item.count})`);
        }
      }
    } catch (error) {
      fail(ogRel, error.message);
    }
  }

  /* ---------- 6. every other brand asset is free of the legacy palette ---------- */

  const handled = new Set([
    DESKTOP_ICO,
    DESKTOP_PNG,
    INSTALLER_ICO,
    LOGO_SVG,
    ...PAGE_RASTERS.map(([rel]) => rel),
    faviconName ? faviconRel : "",
    ogName ? ogRel : ""
  ]);
  // The landing hero is a real screenshot of the product (a labelled design preview), not brand
  // artwork: its pixels are content, so a text-antialias fringe or a control colour in the
  // capture must not trip the legacy-palette scan. It is still content-addressed through the
  // manifest and linked by the page; only the pixel scan is skipped, and only for the linked
  // fingerprinted `local-page-preview.<10hex>.png` (not for any other PNG that lands beside it).
  const heroName = manifest?.["local-page-preview.png"];
  const heroRel = typeof heroName === "string" && /^local-page-preview\.[0-9a-f]{10}\.png$/.test(heroName) ? `${LANDING_ASSETS}/${heroName}` : "";
  if (heroRel && (manifest?.["local-page-preview.png"] === heroName) && html.includes(`assets/${heroName}`)) {
    handled.add(heroRel);
    assetsChecked.push(heroRel);
  }
  scanLegacyImages(resolvedRoot, LANDING_ASSETS, handled, fail);
  scanLegacyImages(resolvedRoot, "device/installer/assets", handled, fail);
  scanLegacyImages(resolvedRoot, "device/console-page/assets", handled, fail);
  scanLegacyImages(resolvedRoot, "device/desktop-electron", handled, fail);

  const uniqueAssets = [...new Set(assetsChecked)];
  return { root: resolvedRoot, assetsChecked: uniqueAssets, failures };
}

function parseArgs(argv) {
  const options = { root: repoRoot, verbose: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--root") {
      const value = argv[i + 1];
      if (!value) throw new Error("--root needs a directory");
      options.root = resolve(value);
      i += 1;
    } else if (arg === "--verbose" || arg === "-v") {
      options.verbose = true;
    } else if (arg === "--help" || arg === "-h") {
      options.help = true;
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return options;
}

function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`brand-assets: ${error.message}`);
    process.exit(2);
  }
  if (options.help) {
    console.log("usage: node scripts/check-brand-assets.mjs [--root <dir>] [--verbose]");
    return;
  }

  const result = checkBrandAssets({ root: options.root });
  if (options.verbose) {
    console.log("brand assets checked:");
    for (const rel of result.assetsChecked) console.log(`  ${rel}`);
  }
  if (result.failures.length > 0) {
    console.error(`brand-assets: ${result.failures.length} problem(s) across ${result.assetsChecked.length} assets`);
    for (const failure of result.failures) console.error(`  FAIL ${failure.path}: ${failure.message}`);
    process.exit(1);
  }
  console.log(
    `brand-assets: ok — ${result.assetsChecked.length} assets verified: light mark present, ` +
      "dark tile and legacy sunrise/terracotta absent, sizes, hashes and references consistent"
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
