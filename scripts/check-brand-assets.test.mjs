// Regressions for the brand-asset gate. Every test works on a private copy of the committed
// assets under a temp `--root`, mutates one brand fact, and requires a precise failure; the
// authoritative tree is never written to.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";
import { checkBrandAssets } from "./check-brand-assets.mjs";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));
const script = fileURLToPath(new URL("./check-brand-assets.mjs", import.meta.url));

// Everything the gate reads, copied as a clean fixture.
const FIXTURE_PATHS = [
  "device/desktop-electron/icon.ico",
  "device/desktop-electron/icon.png",
  "device/installer/assets",
  "device/console-page/assets",
  "device/console-page/web/src/logo.svg",
  "landing/og.html",
  "landing/public/index.html",
  "landing/public/assets"
];

function withFixture(run) {
  const root = mkdtempSync(join(tmpdir(), "brand-assets-"));
  try {
    for (const rel of FIXTURE_PATHS) {
      const target = join(root, rel);
      mkdirSync(dirname(target), { recursive: true });
      cpSync(join(repoRoot, rel), target, { recursive: true });
    }
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const messages = (result) => result.failures.map((failure) => `${failure.path}: ${failure.message}`).join("\n");
const hash10 = (buffer) => createHash("sha256").update(buffer).digest("hex").slice(0, 10);

function readManifest(root) {
  const path = join(root, "landing/public/assets/manifest.json");
  return { path, value: JSON.parse(readFileSync(path, "utf8")) };
}

function writeManifest(path, value) {
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`);
}

/** Replace the fingerprinted favicon and keep its name, manifest and index link consistent. */
function replaceFavicon(root, svg) {
  const assets = join(root, "landing/public/assets");
  const old = readdirSync(assets).find((name) => /^favicon\..*\.svg$/.test(name));
  const name = `favicon.${hash10(Buffer.from(svg))}.svg`;
  rmSync(join(assets, old));
  writeFileSync(join(assets, name), svg);
  const manifest = readManifest(root);
  manifest.value["favicon.svg"] = name;
  writeManifest(manifest.path, manifest.value);
  const indexPath = join(root, "landing/public/index.html");
  writeFileSync(
    indexPath,
    readFileSync(indexPath, "utf8").replace(/assets\/favicon\.[0-9a-f]{10}\.svg/g, `assets/${name}`)
  );
  return name;
}

/** Replace the fingerprinted OG card and keep its name, manifest and both metas consistent. */
function replaceOg(root, bytes) {
  const assets = join(root, "landing/public/assets");
  const old = readdirSync(assets).find((name) => /^og\..*\.png$/.test(name));
  const name = `og.${hash10(bytes)}.png`;
  rmSync(join(assets, old));
  writeFileSync(join(assets, name), bytes);
  const manifest = readManifest(root);
  manifest.value["og.png"] = name;
  writeManifest(manifest.path, manifest.value);
  const indexPath = join(root, "landing/public/index.html");
  writeFileSync(
    indexPath,
    readFileSync(indexPath, "utf8").replace(/assets\/og\.[0-9a-f]{10}\.png/g, `assets/${name}`)
  );
  return name;
}


/** Replace the fingerprinted hero preview and keep its name, manifest and index links consistent. */
function replaceHero(root, bytes) {
  const assets = join(root, "landing/public/assets");
  const old = readdirSync(assets).find((name) => /^local-page-preview\..*\.png$/.test(name));
  const name = `local-page-preview.${hash10(bytes)}.png`;
  rmSync(join(assets, old));
  writeFileSync(join(assets, name), bytes);
  const manifest = readManifest(root);
  manifest.value["local-page-preview.png"] = name;
  writeManifest(manifest.path, manifest.value);
  const indexPath = join(root, "landing/public/index.html");
  writeFileSync(
    indexPath,
    readFileSync(indexPath, "utf8").replace(/assets\/local-page-preview\.[0-9a-f]{10}\.png/g, `assets/${name}`)
  );
  return name;
}

// Minimal PNG encoder for synthetic cards/rasters (8-bit RGBA, filter 0).
const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buffer) {
  let c = 0xffffffff;
  for (let i = 0; i < buffer.length; i += 1) c = CRC_TABLE[(c ^ buffer[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const tag = Buffer.from(type, "latin1");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([tag, data])), 0);
  return Buffer.concat([length, tag, data, crc]);
}

function makePng(width, height, pixelAt) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  const stride = width * 4;
  const raw = Buffer.alloc(height * (stride + 1));
  for (let y = 0; y < height; y += 1) {
    const row = y * (stride + 1);
    raw[row] = 0;
    for (let x = 0; x < width; x += 1) {
      const [r, g, b, a] = pixelAt(x, y);
      const at = row + 1 + x * 4;
      raw[at] = r;
      raw[at + 1] = g;
      raw[at + 2] = b;
      raw[at + 3] = a;
    }
  }
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw)),
    pngChunk("IEND", Buffer.alloc(0))
  ]);
}

const LIGHT_TILE = '<rect x="1" y="1" width="46" height="46" rx="10" fill="#FFFFFF" stroke="#121214" stroke-width="2"/>';
const INK_S_PATH =
  '<path d="M32.5 17 H20 C16.9 17 15.5 19.2 15.5 22.5 C15.5 25.8 18 28 21.5 28 H26.5 C30 28 32.5 30.2 32.5 33.5 C32.5 36.8 31.1 39 28 39 H15.5" fill="none" stroke="#121214" stroke-width="7" stroke-linecap="square" stroke-linejoin="round"/>';
const ORANGE_ARC_PATH =
  '<path d="M27.5 7.65 A5 5 0 0 1 37.5 7.65" fill="none" stroke="#e8590c" stroke-width="4.5" stroke-linecap="round"/>';

test("the committed asset fixture passes and --root works from the CLI", () => {
  withFixture((root) => {
    const result = checkBrandAssets({ root });
    assert.deepEqual(result.failures, [], messages(result));
    assert.equal(result.assetsChecked.length, 10, "desktop ico/png, installer ico, 3 page rasters, logo, favicon, og, linked hero capture");

    const run = spawnSync(process.execPath, [script, "--root", root, "--verbose"], { encoding: "utf8" });
    assert.equal(run.status, 0, run.stdout + run.stderr);
    assert.match(run.stdout, /brand-assets: ok — 10 assets verified/);
    assert.match(run.stdout, /favicon\.[0-9a-f]{10}\.svg/);
    assert.match(run.stdout, /og\.[0-9a-f]{10}\.png/);
  });
});

test("a dark #121214 tile favicon fails even when its hash, manifest and link match", () => {
  withFixture((root) => {
    const darkSvg = `<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48"><rect x="1" y="1" width="46" height="46" rx="10" fill="#121214" stroke="#FFFFFF" stroke-width="2"/><g transform="translate(24 24) scale(0.9) translate(-24 -24)"><path d="M32.5 17 H20 C16.9 17 15.5 19.2 15.5 22.5 C15.5 25.8 18 28 21.5 28 H26.5 C30 28 32.5 30.2 32.5 33.5 C32.5 36.8 31.1 39 28 39 H15.5" fill="none" stroke="#FFFFFF" stroke-width="7" stroke-linecap="square" stroke-linejoin="round"/><path d="M27.5 7.65 A5 5 0 0 1 37.5 7.65" fill="none" stroke="#e8590c" stroke-width="4.5" stroke-linecap="round"/></g></svg>`;
    replaceFavicon(root, darkSvg);
    const result = checkBrandAssets({ root });
    assert.ok(result.failures.length > 0, "dark tile must fail");
    assert.match(messages(result), /dark #121214 tile present/);
    assert.match(messages(result), /missing the light tile/);
  });
});

test("a light tile with the wrong S geometry fails", () => {
  withFixture((root) => {
    const wrongSvg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48">${LIGHT_TILE}<path d="M20 17 H32" fill="none" stroke="#121214"/>${ORANGE_ARC_PATH}</svg>`;
    replaceFavicon(root, wrongSvg);
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /missing the approved squared-S path/);
  });
});

test("the legacy sunrise palette is rejected in a SVG asset", () => {
  withFixture((root) => {
    writeFileSync(
      join(root, "device/installer/assets/old-sunrise.svg"),
      '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 48 48"><rect width="48" height="48" rx="11" fill="#f59f00"/></svg>'
    );
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /old-sunrise\.svg: legacy legacy sunrise gradient #f59f00 present/);
  });
});

test("the legacy terracotta palette is rejected in a raster asset", () => {
  withFixture((root) => {
    const png = makePng(2, 2, (x, y) => (x === 0 && y === 0 ? [180, 69, 31, 255] : [255, 255, 255, 255]));
    writeFileSync(join(root, "device/installer/assets/old-terracotta.png"), png);
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /old-terracotta\.png: legacy sunrise\/terracotta pixels present: #b4451f legacy terracotta \(1 px\)/);
  });
});

test("the legacy sunrise orange is rejected in a raster asset", () => {
  withFixture((root) => {
    const png = makePng(4, 4, (x, y) => (x === 1 && y === 1 ? [237, 123, 6, 255] : [255, 255, 255, 255]));
    writeFileSync(join(root, "device/console-page/assets/old-sunrise.png"), png);
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /old-sunrise\.png: legacy sunrise\/terracotta pixels present: #ed7b06 legacy sunrise orange \(1 px\)/);
  });
});

test("a favicon whose bytes no longer match its fingerprinted name fails", () => {
  withFixture((root) => {
    const assets = join(root, "landing/public/assets");
    const favicon = readdirSync(assets).find((name) => /^favicon\..*\.svg$/.test(name));
    const path = join(assets, favicon);
    writeFileSync(path, `${readFileSync(path, "utf8")}\n<!-- edited without re-fingerprinting -->\n`);
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /favicon\..*\.svg: content hash [0-9a-f]{10} does not match its fingerprinted name/);
  });
});

test("an old-name favicon left beside the new one fails", () => {
  withFixture((root) => {
    const assets = join(root, "landing/public/assets");
    const favicon = readdirSync(assets).find((name) => /^favicon\..*\.svg$/.test(name));
    writeFileSync(join(assets, "favicon.deadbeef00.svg"), readFileSync(join(assets, favicon)));
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /expected exactly one favicon\*\.svg, found 2/);
    assert.match(messages(result), /favicon\.deadbeef00\.svg: is not listed in manifest\.json/);
  });
});

test("an OG card without the light-mark ink fails even with a matching hash", () => {
  withFixture((root) => {
    const whiteCard = makePng(1200, 630, () => [255, 255, 255, 255]);
    replaceOg(root, whiteCard);
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /carries no ink \(#121214\) pixels/);
    assert.match(messages(result), /carries no orange \(#e8590c\) brand accent/);
  });
});

test("an OG card carrying the legacy palette fails", () => {
  withFixture((root) => {
    const warmCard = makePng(1200, 630, (x, y) => {
      if (x === 10 && y === 10) return [18, 18, 20, 255];
      if (x === 11 && y === 10) return [232, 89, 12, 255];
      if (x === 12 && y === 10) return [180, 69, 31, 255];
      return [255, 255, 255, 255];
    });
    replaceOg(root, warmCard);
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /carries legacy legacy terracotta #b4451f pixels \(1\)/);
  });
});

test("an index og:image pointing at the wrong card fails", () => {
  withFixture((root) => {
    const indexPath = join(root, "landing/public/index.html");
    const html = readFileSync(indexPath, "utf8");
    writeFileSync(indexPath, html.replace(/\/assets\/og\.[0-9a-f]{10}\.png/g, "/assets/og.0000000000.png"));
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /og:image points at .*og\.0000000000\.png/);
    assert.match(messages(result), /twitter:image points at .*og\.0000000000\.png/);
  });
});


test("the linked hero design-preview capture is exempt from the legacy pixel scan", () => {
  withFixture((root) => {
    // A real screenshot may contain a legacy-palette pixel as content (a text antialias fringe
    // tripped the scan on the 2.2.14 capture). It is content-addressed and linked, not a mark.
    const hero = makePng(4, 4, (x, y) => (x === 1 && y === 1 ? [255, 248, 225, 255] : [255, 255, 255, 255]));
    replaceHero(root, hero);
    const result = checkBrandAssets({ root });
    assert.equal(messages(result).includes("local-page-preview"), false, messages(result));
    assert.equal(result.failures.length, 0, messages(result));
  });
});

test("a stray landing PNG beside the linked hero is still scanned", () => {
  withFixture((root) => {
    writeFileSync(
      join(root, "landing/public/assets/old-hero-copy.png"),
      makePng(2, 2, (x, y) => (x === 0 && y === 0 ? [180, 69, 31, 255] : [255, 255, 255, 255]))
    );
    const result = checkBrandAssets({ root });
    assert.match(messages(result), /old-hero-copy\.png: legacy sunrise\/terracotta pixels present/);
  });
});

test("the CLI reports a violation and exits 1", () => {
  withFixture((root) => {
    writeFileSync(
      join(root, "device/console-page/assets/old-sunrise.png"),
      makePng(2, 2, (x, y) => (x === 0 && y === 0 ? [245, 159, 0, 255] : [255, 255, 255, 255]))
    );
    const run = spawnSync(process.execPath, [script, "--root", root], { encoding: "utf8" });
    assert.equal(run.status, 1, run.stdout + run.stderr);
    assert.match(run.stderr, /brand-assets: 1 problem\(s\) across 10 assets/);
    assert.match(run.stderr, /FAIL device\/console-page\/assets\/old-sunrise\.png: legacy sunrise\/terracotta pixels present/);
  });
});
