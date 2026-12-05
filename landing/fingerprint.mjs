#!/usr/bin/env node
// Content-address the static assets served from public/.
//
//   node fingerprint.mjs
//
// Runs from any cwd. Hashes the bytes of each CSS/JS/image asset, renames it to
// `name.<sha256:10>.ext`, and rewrites every reference in the page, the gate, the
// capture scripts and the README. Re-running is a no-op when nothing changed: the
// hash is of the content, not of the current filename.
import { existsSync, readdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const assets = join(root, "public", "assets");
// Sorted so the manifest's key order is independent of the filesystem's readdir order.
const files = readdirSync(assets).filter((f) => /\.(css|js|png|webp|svg)$/.test(f) && !f.endsWith(".map")).sort();

const rewritten = [];
const manifest = {};
for (const file of files) {
  const bytes = readFileSync(join(assets, file));
  const hash = createHash("sha256").update(bytes).digest("hex").slice(0, 10);
  const parts = file.split(".");
  const ext = "." + parts.pop();
  while (/^[a-f0-9]{10}$/.test(parts[parts.length - 1] || "")) parts.pop();
  const base = parts.join(".");
  const target = `${base}.${hash}${ext}`;
  manifest[base + ext] = target;
  if (target !== file) {
    renameSync(join(assets, file), join(assets, target));
    rewritten.push(`${file} -> ${target}`);
  }
}

// Stable key order regardless of how the directory happened to be enumerated.
const ordered = Object.fromEntries(Object.keys(manifest).sort().map((key) => [key, manifest[key]]));
const textFiles = [
  "public/index.html",
  "og.html",
  "check.mjs",
  "browser-gate.mjs",
  "capture-hero.sh",
  "capture-activity.mjs",
  "redact-panel.mjs",
  "render-og.sh",
  "README.md"
];
for (const rel of textFiles) {
  const path = join(root, rel);
  let text = readFileSync(path, "utf8");
  let changed = false;
  for (const [original, hashed] of Object.entries(ordered)) {
    // Explicit: original name, optional prior hash, extension.
    const name = original.replace(/(\.[^.]+)$/, "");
    const ext = original.slice(name.length);
    const nameRe = name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const pattern = new RegExp(`${nameRe}(?:\\.[a-f0-9]{10})*\\${ext}`, "g");
    const next = text.replace(pattern, hashed);
    if (next !== text) { text = next; changed = true; }
  }
  if (changed) writeFileSync(path, text);
}

const manifestPath = join(assets, "manifest.json");
const serialized = JSON.stringify(ordered, null, 2) + "\n";
const current = existsSync(manifestPath) ? readFileSync(manifestPath, "utf8") : null;
if (current !== serialized) writeFileSync(manifestPath, serialized);
console.log(`fingerprint: ${files.length} assets, ${rewritten.length} renamed`);
for (const line of rewritten) console.log("  " + line);
