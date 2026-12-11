#!/usr/bin/env node
// Produce the record section's activity image from a REAL panel render, redacted, offline.
//
//   node capture-activity.mjs
//   CHROME=/path/to/chrome PLAYWRIGHT_CORE=/path/to/playwright-core node capture-activity.mjs
//
// The approved landing design asked for a real activity capture; a live console screenshot is
// not reachable from this offline checkout (the console's 7738 upstream is not on this host).
// This script takes the next honest source instead: the device's own render_panel_for_review
// `working` variant, which renders an attached session and its recorded call. The capture is
// redacted by redact-panel.mjs (same fail-closed checks as the hero) and cropped to the panel's
// AI-activity section at 2x, so its small text stays readable in the page.
import { execFileSync } from "node:child_process";
import { createRequire } from "node:module";
import { readFileSync, writeFileSync, mkdirSync, cpSync, rmSync, existsSync } from "node:fs";
import { resolveChrome } from "../scripts/chrome-path.mjs";
import http from "node:http";
import path from "node:path";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const root = dirname(fileURLToPath(import.meta.url));
const worktree = resolve(root, "..");
const work = resolve(worktree, "device/target/landing-activity-capture");
const fixtures = resolve(work, "fixtures");
const served = resolve(fixtures, "panel");
const out = resolve(root, "public/assets/activity-redacted.b8776750c3.png");

const cargo = process.env.CARGO || resolve(process.env.HOME || "", ".cargo/bin/cargo");
const pwPath = process.env.PLAYWRIGHT_CORE
  || resolve(worktree, "tools/playwright/node_modules/playwright-core");
const pw = require(pwPath);

// The browser is resolved only after `pw` loads, and checked now rather
// than at launch below: the cargo render in step 1 takes minutes, so a
// missing browser must fail fast here instead of after that work. Env
// overrides win (same order as the shared resolver); a custom
// PLAYWRIGHT_CORE's own executablePath() wins next -- existsSync-filtered,
// since that API returns a dead path instead of throwing when its browser
// is missing -- and the shared resolver (locked tools/playwright, then the
// cache glob) is the fallback.
const envChrome = [
  process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
  process.env.CHROME,
  process.env.PERF_GATE_CHROME,
].find((candidate) => candidate && existsSync(candidate));
let chrome = envChrome;
if (!chrome && process.env.PLAYWRIGHT_CORE) {
  try {
    const custom = pw.chromium.executablePath();
    if (custom && existsSync(custom)) chrome = custom;
  } catch {}
}
chrome ??= resolveChrome();
if (!chrome || !existsSync(chrome)) {
  console.error("capture-activity: no usable Chromium found (set CHROME=... or install the locked Playwright browser)");
  process.exit(1);
}

// 1. Render the real panel fixtures with the product's own test hook.
rmSync(work, { recursive: true, force: true });
mkdirSync(fixtures, { recursive: true });
const cargoEnv = { ...process.env, SUMMRISE_PANEL_DIR: fixtures };
execFileSync(cargo, ["test", "-p", "summrise-device", "--bin", "summrise-device",
  "--", "--ignored", "render_panel_for_review"], {
  cwd: resolve(worktree, "device"), env: cargoEnv, stdio: "ignore",
});
mkdirSync(served, { recursive: true });
cpSync(resolve(worktree, "device/device/assets"), served, { recursive: true, force: true });

// 2. Redact and freeze exactly as the hero does; no empty capture may reach the page.
execFileSync(process.execPath, [resolve(root, "redact-panel.mjs"),
  resolve(fixtures, "panel-workspace-working.html"), resolve(served, "panel.html"), "--static"],
  { stdio: "inherit" });
const html = readFileSync(resolve(served, "panel.html"), "utf8");
for (const [label, pattern, shouldBeAbsent] of [
  ["a recorded call", /class="chip">1 call</, false],
  ["an empty call record", /0 calls/, true],
  ["a disconnected live view", /Live updates disconnected/, true],
]) {
  if (pattern.test(html) === shouldBeAbsent) {
    console.error(`capture-activity: refusing to render — ${label}`);
    process.exit(1);
  }
}

// 3. Serve only the redacted fixture on loopback.
const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css",
  ".png": "image/png", ".svg": "image/svg+xml" };
const server = http.createServer((req, res) => {
  const rel = decodeURIComponent(new URL(req.url, "http://127.0.0.1").pathname);
  const file = resolve(served, "." + rel);
  if (!file.startsWith(served)) { res.writeHead(403).end(); return; }
  let body;
  try { body = readFileSync(file); } catch { res.writeHead(404).end("not found"); return; }
  res.writeHead(200, { "content-type": mime[path.extname(file)] || "application/octet-stream" });
  res.end(body);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const base = `http://127.0.0.1:${server.address().port}/`;

// 4. Crop the AI-activity section of the real render at 2x for legibility.
const browser = await pw.chromium.launch({ executablePath: chrome, headless: true,
  args: ["--no-sandbox", "--disable-gpu", "--no-zygote", "--hide-scrollbars"] });
try {
  const page = await browser.newPage({ viewport: { width: 1155, height: 778 }, deviceScaleFactor: 2 });
  await page.goto(base + "panel.html", { waitUntil: "domcontentloaded", timeout: 20000 });
  // The final-view layout renders every route's view and hides all but the route's own; the
  // AI-activity section lives in the `work` view. Show that view exactly as its route does (one
  // visible pane and the body's view fact) instead of screenshotting a hidden element.
  await page.evaluate(() => {
    const pane = document.querySelector('[data-view-pane="work"]');
    if (!pane) throw new Error("no work view pane in the rendered panel");
    for (const other of document.querySelectorAll('[data-view-pane]')) other.hidden = other !== pane;
    document.body.dataset.machineView = 'work';
  });
  const section = await page.$("section.workspace-activity");
  if (!section) throw new Error("no AI-activity section in the rendered panel");
  const text = await section.innerText();
  if (!/1 call/.test(text) || !/pty session-1/.test(text) || /0 calls/.test(text)) {
    throw new Error("the captured section is not the active-session state");
  }
  mkdirSync(dirname(out), { recursive: true });
  writeFileSync(out, await section.screenshot());
} finally {
  await browser.close();
  server.close();
}
console.log(`capture-activity: wrote ${path.relative(root, out)}`);
