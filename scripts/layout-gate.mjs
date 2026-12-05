// The layout gate: every page in a directory, at every width, must fit the window.
//
// Two callers: the device panel (rendered by `render_panel_for_review`) and the landing page in
// `landing/public`. The console page is measured by its own screenshot harness instead; this gate
// never sees it. It drives headless Chrome over the DevTools protocol to measure what a screenshot
// only shows to an eye — a card hiding a horizontal scrollbar, content painted past its clipping
// box, a page without one h1.
//
//   node scripts/layout-gate.mjs /tmp/panel-pages 390 1280
//   node scripts/layout-gate.mjs landing/public 390 768 1280
//
// Exits 1 on a failure, 2 when no Chromium is found.
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

// Absolute, always: `file://landing/public/index.html` is not a URL a browser can open, and Chrome
// answers it with its own error page — which passed every measurement until this line existed.
const pagesDir = resolve(process.argv[2] ?? "");
const widths = process.argv.slice(3).map(Number).filter(Boolean);
if (!process.argv[2] || widths.length === 0) {
  console.error("usage: node scripts/layout-gate.mjs <pages-dir> [width ...]");
  process.exit(2);
}

// The browser is whichever Chromium this machine has; CI's runner ships `google-chrome` and a
// developer's box may ship `chromium`, so the gate asks instead of assuming.
const which = (name) => {
  const attempt = spawnSync(name, ["--version"], { stdio: "ignore" });
  return attempt.status === 0 ? name : null;
};
let chrome = null;
for (const name of [
  process.env.CHROME,
  "google-chrome",
  "google-chrome-stable",
  "chromium",
  "chromium-browser"
].filter(Boolean)) {
  // Stop at the first hit: probing every candidate starts four spare browsers on an IO-starved host.
  chrome = which(name);
  if (chrome) break;
}
if (!chrome) {
  console.error("no Chromium found (set CHROME=/path/to/chrome)");
  process.exit(2);
}
// Chrome on a loaded host (or one noisy about D-Bus) can take much longer than 15 s to publish
// DevToolsActivePort, and a single cold start can fail outright. Wait up to READY_TIMEOUT_MS, then
// respawn once with a fresh profile before declaring startup broken. Both the wait and the retry
// stay bounded, and the failure path prints why instead of a bare timeout.
const configuredTimeout = Number(process.env.LAYOUT_GATE_READY_TIMEOUT_MS);
const READY_TIMEOUT_MS =
  Number.isFinite(configuredTimeout) && configuredTimeout >= 1000 ? configuredTimeout : 40_000;
const READY_POLL_MS = 100;
const MAX_LAUNCHES = 2;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function launchBrowser() {
  // Fresh profile per launch: a stale DevToolsActivePort from a dead Chrome is worse than no port.
  const profile = mkdtempSync(join(tmpdir(), "console-layout-"));
  const browser = spawn(
    chrome,
    [
      "--headless=new",
      "--disable-gpu",
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--hide-scrollbars",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      "about:blank"
    ],
    { stdio: ["ignore", "ignore", "pipe"] }
  );
  let stderr = "";
  browser.stderr.on("data", (chunk) => {
    stderr = (stderr + chunk.toString()).slice(-4000);
  });
  browser.on("error", (error) => {
    stderr = (`${stderr}\nspawn error: ${error.message}`).slice(-4000);
  });
  return { browser, profile, stderr: () => stderr };
}

function startupDiagnostics(session, label, waitedMs) {
  const portFile = join(session.profile, "DevToolsActivePort");
  let portState;
  try {
    portState = `present ${JSON.stringify(readFileSync(portFile, "utf8").slice(0, 120))}`;
  } catch (error) {
    portState = `absent (${error.code})`;
  }
  const exit = session.browser.exitCode ?? session.browser.signalCode ?? "running";
  console.error(
    `[layout-gate] ${label}: waited ${waitedMs}ms; chrome ${chrome} exit=${exit}; ` +
      `DevToolsActivePort ${portState}; profile ${session.profile}; ` +
      `DBUS_SESSION_BUS_ADDRESS=${process.env.DBUS_SESSION_BUS_ADDRESS || "(unset)"}; ` +
      `XDG_RUNTIME_DIR=${process.env.XDG_RUNTIME_DIR || "(unset)"}`
  );
  console.error(
    `[layout-gate] ${label}: chrome stderr tail:\n${session.stderr().trim().slice(-1500) || "(empty)"}`
  );
}

async function waitForPort(session, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const text = readFileSync(join(session.profile, "DevToolsActivePort"), "utf8");
      const port = Number(text.split("\n")[0]);
      if (Number.isInteger(port) && port > 0) return port;
    } catch {
      // Not published yet, or the profile directory is still being created.
    }
    if (session.browser.exitCode !== null || session.browser.signalCode !== null) break;
    await sleep(READY_POLL_MS);
  }
  return null;
}

let session;
let port = null;
for (let attempt = 1; attempt <= MAX_LAUNCHES; attempt += 1) {
  session = launchBrowser();
  const started = Date.now();
  port = await waitForPort(session, READY_TIMEOUT_MS);
  if (port !== null) break;
  const waited = Date.now() - started;
  startupDiagnostics(session, `startup attempt ${attempt}/${MAX_LAUNCHES} failed`, waited);
  session.browser.kill();
  try {
    rmSync(session.profile, { recursive: true, force: true });
  } catch {
    // A profile Chrome still holds is the operating system's to clean up.
  }
  if (attempt < MAX_LAUNCHES) {
    console.error("[layout-gate] respawning Chrome once with a fresh profile...");
  }
}
if (port === null) {
  console.error("the browser never opened its debugging port");
  process.exit(2);
}
const browser = session.browser;
const profile = session.profile;

// The port file can precede the HTTP endpoint by a moment; give that endpoint a short bounded
// chance before turning a startup race into a failure.
let targets;
for (let attempt = 1; attempt <= 10; attempt += 1) {
  try {
    targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    break;
  } catch (error) {
    if (attempt === 10) {
      startupDiagnostics(session, `DevTools HTTP ${port}/json/list unreachable`, attempt * READY_POLL_MS);
      console.error(`fetch: ${error}`);
      process.exit(2);
    }
    await sleep(READY_POLL_MS);
  }
}
const page = targets.find((target) => target.type === "page");
const socket = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
  socket.onopen = resolve;
  socket.onerror = reject;
});

let next = 0;
const pending = new Map();
socket.onmessage = (event) => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    pending.get(message.id)(message);
    pending.delete(message.id);
  }
};
const send = (method, params = {}) =>
  new Promise((resolve) => {
    const id = (next += 1);
    pending.set(id, resolve);
    socket.send(JSON.stringify({ id, method, params }));
  });

const probe = `(() => {
  const w = window.innerWidth;
  const doc = document.documentElement;
  // One visibility rule for every check instead of a different ad-hoc filter per check. A closed
  // <details> hides its disclosure body (only the summary is rendered), and a fixed layer parked
  // wholly off screen — the console's unfocused skip link, an off-canvas drawer — is inert until
  // something brings it in. Neither is visible body text and neither may raise a layout failure.
  const hiddenBox = (node) => {
    for (let a = node; a; a = a.parentElement) {
      const cs = getComputedStyle(a);
      if (cs.clip && cs.clip.startsWith("rect(0px, 0px, 0px, 0px)")) return true;
    }
    return false;
  };
  const visible = (el) => {
    for (let a = el; a; a = a.parentElement) {
      const s = getComputedStyle(a);
      if (s.display === "none" || s.visibility === "hidden" || Number(s.opacity) === 0) return false;
      if (a !== el && a.tagName === "DETAILS" && !a.open) return false;
    }
    if (hiddenBox(el)) return false;
    if (getComputedStyle(el).position === "fixed") {
      const r = el.getBoundingClientRect();
      if (r.bottom <= 0 || r.top >= innerHeight || r.right <= 0 || r.left >= w) return false;
    }
    return true;
  };
  // The shell gives the content pane its own scroll box, so a too-wide card does not widen the
  // document — it raises a horizontal scrollbar inside the pane. Both are the same failure and both
  // are measured.
  const panes = [];
  document.querySelectorAll("*").forEach((el) => {
    if (!visible(el)) return;
    const cs = getComputedStyle(el);
    if (cs.overflowX !== "auto" && cs.overflowX !== "scroll") return;
    const over = el.scrollWidth - el.clientWidth;
    if (over > 1) {
      const name =
        el.tagName.toLowerCase() +
        (el.id ? "#" + el.id : "") +
        (el.className ? "." + String(el.className).split(" ")[0] : "");
      panes.push(name + " +" + over);
    }
  });
  // An element that neither the window nor any scroll box can reach is clipped content.
  const clipped = [];
  const edge = (el) => {
    for (let a = el.parentElement; a; a = a.parentElement) {
      const cs = getComputedStyle(a);
      if (hiddenBox(a)) continue;
      const o = cs.overflowX;
      if (o === "auto" || o === "scroll") return null;
      if (o === "hidden" || o === "clip") return a.getBoundingClientRect().right;
    }
    return w;
  };
  document.querySelectorAll("*").forEach((el) => {
    const cs = getComputedStyle(el);
    if (!visible(el) || cs.position === "fixed") return;
    const r = el.getBoundingClientRect();
    if (r.width <= 0) return;
    const limit = edge(el);
    if (limit !== null && r.right > limit + 1) {
      clipped.push(el.tagName.toLowerCase() + (el.id ? "#" + el.id : "") + " right=" + Math.round(r.right) + " limit=" + Math.round(limit));
    }
  });
  const docOverflow = doc.scrollWidth > w + 1;
  // M0-T6 ops-parity facts. Only structural evidence leaves the page: no payload text, URLs or
  // attribute values. The node side scores these besides width/height, so a painted page cannot
  // pass the gate while silently regressing the approved Ops workspace semantics.
  const painted = el => {
    const cs = getComputedStyle(el);
    return cs.display !== 'none' && cs.visibility !== 'hidden' && el.getClientRects().length > 0;
  };
  const versionNodes = [...document.querySelectorAll('body *')].filter(el =>
    !el.closest('style,script,[hidden],.xterm') && painted(el)
    && [...el.childNodes].some(n => n.nodeType === 3 && /\\bv?\\d+\\.\\d+\\.\\d+/.test(n.textContent || '')));
  const ops = {
    // Ops parity belongs to the device panel only (see device-ui-a11y.mjs). The landing page is
    // measured by this gate too, but has no Ops workspace nav/strip/details; mark it so the node
    // side keeps the original width/h1 contract there instead of imposing panel semantics on it.
    isPanel: !!document.querySelector('[data-machine-view], .local-tabbar, .ops-status, #machine-details'),
    pageTokens: document.querySelectorAll('[aria-current="page"]').length,
    viewNavCurrents: document.querySelectorAll('.final-nav [aria-current="page"], .local-tabbar [aria-current="page"]').length,
    versionSites: versionNodes.length,
    versionInMachine: versionNodes.every(el => !!el.closest('#machine-details')),
    emptyKeys: [...document.querySelectorAll('[data-empty-key]')].map(el => el.dataset.emptyKey),
    cardKinds: [...document.querySelectorAll('[data-ui-card]')].map(el => el.dataset.uiCard),
    appBarLabels: [...document.querySelectorAll('.local-tabbar a')].filter(painted).map(a =>
      [...a.childNodes].filter(n => n.nodeType === 3 || (n.nodeType === 1 && n.getAttribute('aria-hidden') !== 'true'))
        .map(n => n.textContent).join('').trim()),
    artifacts: [...document.querySelectorAll('.ops-artifacts')].filter(painted).length,
  };
  // **ONE BLOCK MUST NOT SWALLOW THE PAGE.** Width overflow was the only thing measured, so a single
  // pre block 2883 px tall — 128 lines of JSON on the live System page — passed every gate while pushing
  // the rest of the page below the fold. Only blocks that are a unit of content are counted: a table
  // is tall because it has rows, a code block is tall because nobody bounded it.
  // **A BOX THAT DOES NOT HOLD ITS CONTENT.** The panel's action wrapped inside a fixed 56 px header
  // and printed on top of the paragraph below it: no width overflow, no clipping, nothing the width
  // rule could see. A container with overflow:visible whose flow children end below it is the
  // shape of that bug. Absolutely positioned children are overlays by design (menus, popups) and are
  // not counted.
  const spill = [];
  document.querySelectorAll("*").forEach((el) => {
    const cs = getComputedStyle(el);
    if (!visible(el) || cs.overflow !== "visible") return;
    const box = el.getBoundingClientRect();
    if (box.height <= 0) return;
    // Start at -Infinity, not 0: a childless box whose own bottom is above the viewport has no
    // flow child and cannot spill; starting at 0 fabricated a skip-link spill in every console cell.
    let bottom = -Infinity;
    for (const child of el.children) {
      const s = getComputedStyle(child);
      if (s.position === "absolute" || s.position === "fixed") continue;
      if (!visible(child)) continue;
      const r = child.getBoundingClientRect();
      if (r.height > 0) bottom = Math.max(bottom, r.bottom);
    }
    if (bottom > box.bottom + 4) {
      const cls = String(el.className || "").trim().replace(/\s+/g, ".");
      spill.push(el.tagName.toLowerCase() + (cls ? "." + cls : "") + " by " + Math.round(bottom - box.bottom));
    }
  });
  const tall = [];
  document.querySelectorAll("pre, img, blockquote, .code-block").forEach((el) => {
    if (!visible(el)) return;
    const r = el.getBoundingClientRect();
    if (r.height > innerHeight * 2) {
      const cls = String(el.className || "").trim().replace(/\\s+/g, ".");
      tall.push(el.tagName.toLowerCase() + (cls ? "." + cls : "") + " h=" + Math.round(r.height));
    }
  });
  return JSON.stringify({
    width: w,
    ops,
    docOverflow,
    scrollWidth: doc.scrollWidth,
    h1: document.querySelectorAll("h1").length,
    overflow: docOverflow || panes.length > 0 || clipped.length > 0 || tall.length > 0 || spill.length > 0,
    panes: panes.slice(0, 4),
    clipped: clipped.slice(0, 4),
    tall: tall.slice(0, 4),
    spill: spill.slice(0, 4)
  });
})()`;

await send("Page.enable");
const shots = process.env.LAYOUT_SHOTS || "";
if (shots) mkdirSync(shots, { recursive: true });
if (!existsSync(pagesDir)) {
  console.error(`no such directory: ${pagesDir}`);
  process.exit(2);
}
const pages = readdirSync(pagesDir)
  .filter((name) => name.endsWith(".html"))
  .sort();
if (pages.length === 0) {
  console.error(`no pages in ${pagesDir}`);
  process.exit(2);
}
let failures = 0;
for (const width of widths) {
  for (const name of pages) {
    // The override is per document: setting it once per width let the first page of each width be
    // measured at the browser's own viewport.
    await send("Emulation.setDeviceMetricsOverride", {
      width,
      // The measurement viewport. A reviewer who wants a taller picture (the landing shot has to hold
      // three device rows) asks for one; the gate itself always measures the window it was given.
      height: Number(process.env.LAYOUT_VIEWPORT_HEIGHT || 900),
      deviceScaleFactor: 1,
      // `mobile: true` hands layout to the page's meta viewport, which is how a 1200px element in a
      // bare test page measured a 1208px viewport at width 390. The gate measures the CSS viewport
      // it asked for.
      mobile: false
    });
    const url = pathToFileURL(join(realpathSync(pagesDir), name)).href;
    const navigation = await send("Page.navigate", { url });
    // A navigation Chrome refused is not a page that fits: it is Chrome's own error document.
    if (navigation.result && navigation.result.errorText) {
      failures += 1;
      console.log(`FAIL ${name} @${width}: ${navigation.result.errorText} (${url})`);
      continue;
    }
    // The evaluation must land in the new document, after layout: a fixed sleep raced the load and
    // measured the previous page's viewport.
    for (let attempt = 0; attempt < 40; attempt += 1) {
      const ready = await send("Runtime.evaluate", {
        expression: "document.readyState",
        returnByValue: true
      });
      if (ready.result.result.value === "complete") break;
      await sleep(50);
    }
    await send("Runtime.evaluate", {
      expression: "new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))",
      awaitPromise: true
    });
    const answer = await send("Runtime.evaluate", { expression: probe, returnByValue: true });
    const result = JSON.parse(answer.result.result.value);
    // Ops-parity failures are first-class gate failures, not debug notes. The closed vocabularies
    // match the Rust renderer's E1–E7 and ten ui_card values; expectations are only ever tightened.
    const semanticNotes = [];
    if (result.ops && result.ops.isPanel) {
      const allowedEmpty = ['E1', 'E2', 'E3', 'E4', 'E5', 'E6', 'E7'];
      const allowedCards = ['agent_step', 'browser', 'screenshot', 'terminal', 'file_diff',
        'screen_op', 'file_op', 'release_ci', 'approval', 'decision'];
      const ops = result.ops;
      if (ops.pageTokens > 2) semanticNotes.push(`aria-current page tokens=${ops.pageTokens}`);
      if (ops.viewNavCurrents > 0) semanticNotes.push(`non-route current=${ops.viewNavCurrents}`);
      if (ops.versionSites > 1 || !ops.versionInMachine) semanticNotes.push(`version sites=${ops.versionSites} inMachine=${ops.versionInMachine}`);
      if (ops.emptyKeys.some(key => !allowedEmpty.includes(key))) semanticNotes.push(`empty=${ops.emptyKeys.join(',')}`);
      if (ops.cardKinds.some(key => !allowedCards.includes(key))) semanticNotes.push(`card=${ops.cardKinds.join(',')}`);
      if (width <= 700 && ops.appBarLabels.join('|') !== 'Ops|Activity|Terminal|Machine') semanticNotes.push(`appbar=${ops.appBarLabels.join('|')}`);
    }
    if (shots) {
      const picture = await send("Page.captureScreenshot", { format: "png" });
      writeFileSync(
        join(shots, `${name.replace(/\.html$/, "")}-${width}.png`),
        Buffer.from(picture.result.data, "base64")
      );
    }
    const ok = !result.overflow && result.h1 === 1 && semanticNotes.length === 0;
    if (!ok) failures += 1;
    if (process.env.LAYOUT_EVAL && name === process.env.LAYOUT_PAGE) {
      const deep = await send("Runtime.evaluate", {
        expression: process.env.LAYOUT_EVAL,
        returnByValue: true
      });
      console.log(name, width, JSON.stringify(deep.result.result.value));
    }
    if (process.env.LAYOUT_DEBUG) console.log(name, width, answer.result.result.value);
    let note = result.overflow
      ? [
          result.docOverflow ? `overflow ${result.scrollWidth}>${result.width}` : "",
          (result.panes || []).length ? `panes=${result.panes.join(",")}` : "",
          (result.clipped || []).length ? `clipped=${result.clipped.join(",")}` : "",
          (result.tall || []).length ? `tall=${result.tall.join(",")}` : "",
          (result.spill || []).length ? `spill=${result.spill.join(",")}` : ""
        ]
          .filter(Boolean)
          .join(" ")
      : result.h1 !== 1
        ? `h1=${result.h1}`
        : "";
    if (semanticNotes.length) {
      if (process.env.LAYOUT_DEBUG_SEMANTICS) console.log(`SEMANTIC ${name} @${width}: ${semanticNotes.join(" ")}`);
      note = [note, semanticNotes.join(" ")].filter(Boolean).join(" ");
    }
    if (!ok) console.log(`FAIL ${name} @${width}: ${note}`);
  }
}
socket.close();
browser.kill();
try {
  rmSync(profile, { recursive: true, force: true });
} catch {
  // A profile Chrome still holds is the operating system's to clean up; the gate has answered.
}
console.log(`${pages.length} pages x ${widths.join("/")} -> ${failures} failure(s)`);
process.exit(failures === 0 ? 0 : 1);
