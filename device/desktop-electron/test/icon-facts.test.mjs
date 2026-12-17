// THE BRAND ICON FACTS (local-first architecture, 2026-12-17 §7; light-variant ruling 19:30).
//
// The tray, taskbar/window and packaged executable all carry the approved brand mark: the LIGHT
// tile (white #FFFFFF ground, ink #121214 border and squared-S, orange sun arc #e8590c) — not the
// dark tile that preceded the 19:30 operator ruling, not the legacy orange sunrise mark and not
// stock Electron. The canonical vector is `device/console-page/web/src/logo.svg`. This suite decodes
// the committed `icon.ico` (multi-size PNG entries 16..256) and `icon.png` (256px) with node
// builtins, pins the light palette/geometry facts, checks the approved raster entries against
// `device/console-page/assets`, and pins the wiring that makes the tray, main window, session
// windows and the Windows executable builder use those two files.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const ROOT = new URL("../", import.meta.url);
const readFile = (p) => readFileSync(new URL(p, ROOT));
const sha256 = (buf) => createHash("sha256").update(buf).digest("hex");

const INK = [18, 18, 20];
const WHITE = [255, 255, 255];
const ORANGE = [232, 89, 12];

/** Minimal RGBA/RGB PNG decoder (8-bit, non-interlaced; the only kind the icons use). */
function decodePng(buf) {
  assert.equal(buf.subarray(0, 8).toString("hex"), "89504e470d0a1a0a", "PNG signature");
  let pos = 8;
  let width = 0, height = 0, colorType = 0, bitDepth = 0;
  const idat = [];
  while (pos < buf.length) {
    const len = buf.readUInt32BE(pos);
    const type = buf.toString("latin1", pos + 4, pos + 8);
    pos += 8;
    const chunk = buf.subarray(pos, pos + len);
    pos += len + 4;
    if (type === "IHDR") {
      width = chunk.readUInt32BE(0);
      height = chunk.readUInt32BE(4);
      bitDepth = chunk[8];
      colorType = chunk[9];
    } else if (type === "IDAT") {
      idat.push(chunk);
    } else if (type === "IEND") {
      break;
    }
  }
  assert.equal(bitDepth, 8, "8-bit PNG");
  assert.equal(colorType, 6, "RGBA PNG");
  const raw = require("node:zlib").inflateSync(Buffer.concat(idat));
  const channels = 4;
  const stride = width * channels;
  const out = Buffer.alloc(height * stride);
  let i = 0;
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[i];
    i += 1;
    const line = Buffer.from(raw.subarray(i, i + stride));
    i += stride;
    for (let x = 0; x < stride; x += 1) {
      const a = x >= channels ? line[x - channels] : 0;
      const b = prev[x];
      const c = x >= channels ? prev[x - channels] : 0;
      let value = line[x];
      if (filter === 1) value = (value + a) & 255;
      else if (filter === 2) value = (value + b) & 255;
      else if (filter === 3) value = (value + ((a + b) >> 1)) & 255;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a);
        const pb = Math.abs(p - b);
        const pc = Math.abs(p - c);
        value = (value + (pa <= pb && pa <= pc ? a : pb <= pc ? b : c)) & 255;
      }
      line[x] = value;
    }
    line.copy(out, y * stride);
    prev = line;
  }
  return { width, height, data: out };
}

function pixel(png, x, y) {
  const at = (y * png.width + x) * 4;
  return [png.data[at], png.data[at + 1], png.data[at + 2], png.data[at + 3]];
}

function counts(png) {
  const c = { ink: 0, white: 0, orange: 0, transparent: 0 };
  for (let p = 0; p < png.width * png.height; p += 1) {
    const at = p * 4;
    const r = png.data[at], g = png.data[at + 1], b = png.data[at + 2], a = png.data[at + 3];
    if (a === 0) c.transparent += 1;
    else if (r === INK[0] && g === INK[1] && b === INK[2]) c.ink += 1;
    else if (r === WHITE[0] && g === WHITE[1] && b === WHITE[2]) c.white += 1;
    else if (r === ORANGE[0] && g === ORANGE[1] && b === ORANGE[2]) c.orange += 1;
  }
  return c;
}

/** Parse an ICO directory: header + 16-byte entries + blobs. */
function parseIco(buf) {
  assert.equal(buf.readUInt16LE(0), 0, "ICO reserved field");
  assert.equal(buf.readUInt16LE(2), 1, "ICO type = icon");
  const count = buf.readUInt16LE(4);
  const entries = [];
  for (let i = 0; i < count; i += 1) {
    const at = 6 + i * 16;
    const width = buf[at] === 0 ? 256 : buf[at];
    const height = buf[at + 1] === 0 ? 256 : buf[at + 1];
    const bitCount = buf.readUInt16LE(at + 6);
    const bytes = buf.readUInt32LE(at + 8);
    const offset = buf.readUInt32LE(at + 12);
    entries.push({ width, height, bitCount, bytes, offset, blob: buf.subarray(offset, offset + bytes) });
  }
  return entries;
}

const ico = parseIco(readFile("icon.ico"));
const png = decodePng(readFile("icon.png"));

test("icon.ico is a multi-size PNG-entry icon from 16 to 256", () => {
  assert.deepEqual(
    ico.map((entry) => `${entry.width}x${entry.height}`),
    ["16x16", "24x24", "32x32", "48x48", "64x64", "128x128", "256x256"],
    "7 PNG entries, ascending 16..256",
  );
  assert.equal(new Set(ico.map((entry) => entry.offset)).size, ico.length, "each entry has its own offset");
  for (const entry of ico) {
    assert.equal(entry.bitCount, 32, `${entry.width}px is 32-bit`);
    assert.equal(entry.blob.subarray(0, 8).toString("hex"), "89504e470d0a1a0a", `${entry.width}px entry is PNG-compressed`);
    assert.equal(entry.blob.readUInt32BE(16), entry.width, `${entry.width}px PNG width`);
    assert.equal(entry.blob.readUInt32BE(20), entry.height, `${entry.height}px PNG height`);
    assert.ok(entry.offset + entry.bytes <= readFile("icon.ico").length, "entry fits in the file");
  }
});

test("icon.png is the 256px approved light mark, identical to the ICO's 256 entry", () => {
  assert.equal(png.width, 256);
  assert.equal(png.height, 256);
  assert.equal(sha256(readFile("icon.png")), sha256(ico.find((entry) => entry.width === 256).blob),
    "icon.png and the 256px ICO entry are the same PNG bytes");
});

test("the mark is the light white-tile + ink-S + orange-arc brand, not the dark tile or legacy sunrise", () => {
  const c = counts(png);
  assert.ok(c.white > 30000, `white tile ground pixels: ${c.white}`);
  assert.ok(c.ink > 12000, `ink border + S pixels: ${c.ink} (the dark tile and the old sunrise had none)`);
  assert.ok(c.orange > 1000, `orange arc pixels: ${c.orange}`);
  assert.ok(c.transparent > 1000, "the rounded tile keeps transparent corners");
  assert.ok(c.white > c.ink, `light tile is white-dominant (white ${c.white} > ink ${c.ink})`);
  // Sample the geometry: white tile ground off the S, the ink top bar of the S, the ink tile border,
  // the orange arc at the top. A regression to the dark tile fails the first two samples.
  assert.deepEqual(pixel(png, 40, 128), [...WHITE, 255], "the tile ground is white #FFFFFF");
  assert.deepEqual(pixel(png, 128, 104), [...INK, 255], "the S is ink #121214");
  assert.deepEqual(pixel(png, 128, 8), [...INK, 255], "the tile border is ink #121214");
  let arcOrange = 0;
  for (let y = 45; y < 80; y += 1) for (let x = 140; x < 200; x += 1) {
    const [r, g, b] = pixel(png, x, y);
    if (r === ORANGE[0] && g === ORANGE[1] && b === ORANGE[2]) arcOrange += 1;
  }
  assert.ok(arcOrange > 200, `the sun arc sits over the top terminal in orange (#e8590c): ${arcOrange} px`);
  // The legacy sunrise mark's dominant orange (#ed7b06 / #dd550b) must not be the ground.
  let legacyOrange = 0;
  for (let p = 0; p < png.width * png.height; p += 1) {
    const at = p * 4;
    const [r, g, b] = [png.data[at], png.data[at + 1], png.data[at + 2]];
    if ((r === 237 && g === 123 && b === 6) || (r === 221 && g === 85 && b === 11)) legacyOrange += 1;
  }
  assert.equal(legacyOrange, 0, "no legacy sunrise-orange ground remains");
});

test("every ICO entry carries the light mark and the approved 16/32/128 rasters match the page assets", () => {
  for (const entry of ico) {
    const decoded = decodePng(entry.blob);
    assert.equal(decoded.width, entry.width);
    assert.equal(decoded.height, entry.height);
    const c = counts(decoded);
    assert.ok(c.ink > 0, `${entry.width}px has the ink border/S`);
    assert.ok(c.white > 0, `${entry.width}px has the white tile`);
    assert.ok(c.white > c.ink, `${entry.width}px is light-dominant (white ${c.white} > ink ${c.ink})`);
    if (entry.width >= 24) assert.ok(c.orange > 0, `${entry.width}px has the orange arc`);
  }
  // The approved page/installer rasters ARE these light renders: 16, 32 and 128 byte-match
  // console-page's brand assets (`icon-16.png`, `icon-32.png`, `icon.png`), which come from the same
  // canonical light mark.
  for (const [size, asset] of [[16, "icon-16.png"], [32, "icon-32.png"], [128, "icon.png"]]) {
    const approved = readFile(`../console-page/assets/${asset}`);
    assert.equal(sha256(ico.find((entry) => entry.width === size).blob), sha256(approved),
      `${size}px ICO entry is the approved console-page raster`);
  }
});

test("tray, window, session and executable packaging all point at the new icon files", () => {
  const policy = require("../src/summrise_shell_policy.js");
  assert.equal(policy.trayIconName("win32"), "icon.ico", "Windows tray resolves icon.ico");
  assert.equal(policy.trayIconName("linux"), "icon.png", "Linux tray resolves icon.png");
  assert.equal(policy.windowIconName(), "icon.png", "BrowserWindow icon resolves icon.png");
  assert.equal(existsSync(new URL("icon.ico", ROOT)), true);
  assert.equal(existsSync(new URL("icon.png", ROOT)), true);

  const main = readFile("src/main.ts").toString("utf8");
  assert.match(main, /function appIcon\(\): string \{\s*return resolveIcon\(trayIconName\(process\.platform\), "tray"\);/,
    "the tray icon is resolved from trayIconName(platform)");
  assert.match(main, /function windowIcon\(\): string \{\s*return resolveIcon\(windowIconName\(\), "window"\);/,
    "the window icon is resolved from windowIconName()");
  assert.match(main, /new Tray\(iconPath \? iconPath : nativeImage\.createEmpty\(\)\)/, "the tray is constructed with the resolved icon");
  assert.match(main, /\.\.\.\(windowIcon\(\) \? \{ icon: windowIcon\(\) \} : \{\}\)/, "the main window passes the resolved icon");
  const sessions = readFile("src/browser-sessions.ts").toString("utf8");
  assert.match(sessions, /\.\.\.\(deps\(\)\.windowIcon\(\) \? \{ icon: deps\(\)\.windowIcon\(\) \} : \{\}\)/,
    "browser-session windows pass the shell's window icon");
  const pkg = JSON.parse(readFile("package.json").toString("utf8"));
  assert.equal(pkg.build.win.icon, "icon.ico", "electron-builder's Windows icon is icon.ico");
  assert.ok(pkg.build.files.includes("icon.ico"));
  assert.ok(pkg.build.files.includes("icon.png"));
});
