#!/usr/bin/env node
// Boot-resilience browser probe: the boot shell paints before wasm and identity, and a failed
// wasm or identity boot ends in a readable panel instead of a blank tab or a permanent "Checking…".
//
//   node scripts/boot-probe.mjs
//
// Three real-Chromium scenarios over the production build (dist/index.html), each on a fresh
// context against a loopback fixture:
//
//   normal            /entry/identity answers 404 (the loopback console has no identity route):
//                     the wasm-free boot shell must be observed BEFORE the identity check, and
//                     the identity check before the app content.
//   identity-failure  /entry/identity answers 500: the page must end in the blocked panel that
//                     names entry_identity_unavailable and says what to do next, not in a
//                     permanent "Checking…" and not in a blank tab.
//   wasm-failure      WebAssembly.instantiate is disabled by an init script: the page must end in
//                     the wasm failure panel (role=alert, a Reload button, a technical detail).
//
// Environment (all optional):
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH  the owned Chromium to launch (an explicit override wins)
//   BOOT_PROBE_JSON                     evidence JSON path (default: ./boot-probe.json)
//   BOOT_PROBE_ROOT                     profile/screenshot directory (default: roomiest tmpfs)

import { chromium } from 'playwright';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, statfsSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import http from 'node:http';
import { homedir, tmpdir } from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const DIST_INDEX = path.join(WEB, 'dist', 'index.html');
const JSON_OUT = path.resolve(process.env.BOOT_PROBE_JSON ?? 'boot-probe.json');

// Chrome writes thousands of small cache files while it starts; the profile belongs where the
// disk is not the bottleneck (same rule, and the same default, as browser-gate.mjs).
function probeRoot() {
  const name = `boot-probe-${process.pid}-${Date.now()}`;
  if (process.env.BOOT_PROBE_ROOT) return path.resolve(process.env.BOOT_PROBE_ROOT);
  try {
    const shm = statfsSync('/dev/shm');
    if (shm.bavail * shm.bsize > 1 << 30) return path.join('/dev/shm', name);
  } catch {}
  return path.join(tmpdir(), name);
}
const OUT = probeRoot();

// The browser is found before it is blamed: explicit override, then Playwright's own answer, then
// the newest intact revision in its cache. This probe never installs a runtime.
function findChromium() {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  const candidates = [];
  try { candidates.push(chromium.executablePath()); } catch {}
  const cache = path.join(homedir(), '.cache', 'ms-playwright');
  try {
    const revisions = readdirSync(cache)
      .filter((entry) => /^chromium-\d+$/.test(entry))
      .sort((a, b) => Number(b.slice('chromium-'.length)) - Number(a.slice('chromium-'.length)));
    for (const revision of revisions) {
      candidates.push(path.join(cache, revision, 'chrome-linux64', 'chrome'));
      candidates.push(path.join(cache, revision, 'chrome-linux', 'chrome'));
    }
  } catch {}
  return candidates.find((candidate) => existsSync(candidate)) || chromium.executablePath();
}
const EXECUTABLE = findChromium();
if (!existsSync(EXECUTABLE)) {
  throw new Error('boot-probe: no installed Chromium; set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH to an existing owned browser');
}

const indexHtml = await readFile(DIST_INDEX).catch((error) => {
  console.error(`boot-probe: cannot read ${DIST_INDEX}: ${error.message}`);
  console.error('boot-probe: build the page first: cd device/console-page/web && npm run build');
  process.exit(2);
});
const htmlSha256 = createHash('sha256').update(indexHtml).digest('hex');

const ICON_FILES = {
  '/favicon.ico': 'icon.png',
  '/assets/icon.png': 'icon.png',
  '/assets/icon-16.png': 'icon-16.png',
  '/assets/icon-32.png': 'icon-32.png'
};
const ICONS = new Map(await Promise.all(Object.entries(ICON_FILES)
  .map(async ([urlPath, file]) => [urlPath, await readFile(path.resolve(WEB, '../assets', file))])));

// The fixture's one knob: what /entry/identity answers. Everything else is the loopback console's
// honest no-such-route answer.
const fixture = { identityStatus: 404, unhandled: [] };
const server = http.createServer((request, response) => {
  const url = new URL(request.url ?? '/', 'http://127.0.0.1');
  const json = (status, body) => {
    response.writeHead(status, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
    response.end(JSON.stringify(body));
  };
  if (request.method === 'GET' && (url.pathname === '/' || url.pathname === '/index.html')) {
    response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
    response.end(indexHtml);
    return;
  }
  if (request.method === 'GET' && ICONS.has(url.pathname)) {
    response.writeHead(200, { 'content-type': 'image/png', 'cache-control': 'no-store' });
    response.end(ICONS.get(url.pathname));
    return;
  }
  // The identity read is a real HTTP request, never a route stub: the scenario's status is the
  // answer the browser actually receives.
  if (request.method === 'GET' && url.pathname === '/entry/identity') {
    if (fixture.identityStatus === 200) return json(200, { error: 'the probe never signs a document' });
    return json(fixture.identityStatus, { error: fixture.identityStatus === 404 ? 'not_found' : 'identity_fixture_failure' });
  }
  // The device-local bootstrap probe: the loopback console has no such route either.
  if (request.method === 'GET' && url.pathname === '/api/panel/bootstrap') return json(404, { error: 'not_found' });
  // The page's first read: an unauthenticated session is what draws the sign-in panel.
  if (request.method === 'GET' && url.pathname === '/session') {
    return json(200, { authenticated: false, access: { configured: false } });
  }
  if (request.method === 'GET' && url.pathname === '/health') {
    return json(200, { status: 'ok', devices: 0, online: 0, version: 'boot-probe' });
  }
  // The activity stream, kept open like the console serves it, so EventSource is not an error.
  if (request.method === 'GET' && url.pathname === '/events') {
    response.writeHead(200, {
      'content-type': 'text/event-stream; charset=utf-8',
      'cache-control': 'no-store',
      'x-accel-buffering': 'no'
    });
    response.write(`event: snapshot\ndata: ${JSON.stringify({ lines: [], running: [] })}\n\n`);
    const timer = setInterval(() => response.write(': ping\n\n'), 25_000);
    request.on('close', () => clearInterval(timer));
    return;
  }
  fixture.unhandled.push(`${request.method} ${url.pathname}`);
  return json(404, { error: 'not_found' });
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const base = `http://127.0.0.1:${server.address().port}`;
console.log(`boot-probe: page at ${base}`);

// The in-page timeline. It runs before any page script (addInitScript), samples the live DOM every
// frame and scans every mutation's added nodes, so a node that existed for one commit is still
// dated by the mutation that carried it. Times are performance.now(), ms since navigation start.
function timelineScript() {
  const t0 = performance.now();
  const events = [];
  const seen = new Set();
  window.__bootProbe = { t0, events, sabotageCalls: 0, sample: null };
  const round = (value) => Math.round(value * 10) / 10;
  function record(name, detail) {
    if (seen.has(name)) return;
    seen.add(name);
    events.push({ name, t: round(performance.now()), ...(detail ? { detail } : {}) });
  }
  function bootShellOf(root) {
    if (!root || root.nodeType !== 1) return null;
    const main = root.matches?.('main[aria-busy="true"]') ? root : root.querySelector?.('main[aria-busy="true"]');
    if (!main) return null;
    const heading = [...main.querySelectorAll('h1')].map((element) => element.textContent.trim());
    const status = [...main.querySelectorAll('[role="status"]')].map((element) => element.textContent.trim());
    if (!heading.includes('Summrise console')) return null;
    if (!status.some((line) => line.includes('Starting the console'))) return null;
    return { ariaBusy: main.getAttribute('aria-busy'), heading, status };
  }
  function scanText(text) {
    if (text.includes('Checking this door')) record('identity-check');
    if (text.includes('Sign in to the console')) record('app-content');
    if (text.includes('did not check out')) record('identity-blocked');
    if (text.includes('The console could not start')) record('wasm-failure');
  }
  // The page is ONE inline HTML file: the bundle's own source is text in a <script>, and it
  // contains every sentence this probe looks for. Only text a person could read counts.
  function visibleText(root) {
    let out = '';
    const walk = (node) => {
      if (node.nodeType === 3) {
        // The parser adds a script's text as its own mutation record, so a bare text node has no
        // tag to filter; its ancestors decide whether a person could ever read it.
        for (let parent = node.parentElement; parent; parent = parent.parentElement) {
          if (['SCRIPT', 'STYLE', 'TEMPLATE', 'NOSCRIPT'].includes(parent.tagName)) return;
        }
        out += node.nodeValue ?? '';
        return;
      }
      if (node.nodeType !== 1) return;
      if (['SCRIPT', 'STYLE', 'TEMPLATE', 'NOSCRIPT'].includes(node.tagName)) return;
      for (const child of node.childNodes) walk(child);
    };
    if (root) walk(root);
    return out;
  }
  function scanNode(node) {
    if (!node) return;
    if (node.nodeType === 1) {
      const shell = bootShellOf(node);
      if (shell) record('boot-shell', shell);
      if (document.getElementById('root')?.childElementCount > 0) record('root-mount');
    }
    scanText(visibleText(node));
  }
  const observer = new MutationObserver((records) => {
    for (const mutation of records) {
      for (const node of mutation.addedNodes) scanNode(node);
      // A shell replaced inside one batch is dated by its removal, and the detail says so.
      for (const node of mutation.removedNodes) {
        if (seen.has('boot-shell')) continue;
        const shell = bootShellOf(node);
        if (shell) record('boot-shell', { ...shell, seenOnlyAtRemoval: true });
      }
    }
    sample();
  });
  observer.observe(document, { subtree: true, childList: true, characterData: true });
  function sample() {
    if (document.body) {
      const shell = bootShellOf(document.body);
      if (shell) record('boot-shell', shell);
      if (document.getElementById('root')?.childElementCount > 0) record('root-mount');
      scanText(visibleText(document.body));
    }
  }
  window.__bootProbe.sample = sample;
  const loop = () => {
    sample();
    if (performance.now() < 20_000) requestAnimationFrame(loop);
  };
  requestAnimationFrame(loop);
  document.addEventListener('DOMContentLoaded', () => { record('domcontentloaded'); sample(); });
  window.addEventListener('load', () => { record('load'); sample(); });
}

// Disable wasm instantiation in the page's own world, before the bundle runs. Both entry points are
// replaced because the glue picks one by input type; the counter proves the break was reached.
function wasmSabotageScript() {
  const fail = (name) => function () {
    if (window.__bootProbe) window.__bootProbe.sabotageCalls += 1;
    throw new Error(`boot-probe: ${name} disabled on purpose to exercise the wasm failure panel`);
  };
  WebAssembly.instantiate = fail('WebAssembly.instantiate');
  if (typeof WebAssembly.instantiateStreaming === 'function') {
    WebAssembly.instantiateStreaming = fail('WebAssembly.instantiateStreaming');
  }
}

const browser = await chromium.launch({
  executablePath: EXECUTABLE,
  headless: true,
  ignoreDefaultArgs: ['--disable-dev-shm-usage'],
  timeout: 600_000
});

const report = {
  probe: 'boot-resilience-browser',
  generatedAt: new Date().toISOString(),
  html: { path: DIST_INDEX, bytes: indexHtml.length, sha256: htmlSha256 },
  chromium: EXECUTABLE,
  base,
  scenarios: {},
  summary: {}
};

function check(list, name, condition, detail) {
  list.push({ name, pass: Boolean(condition), detail: detail ?? null });
}

function excuseConsoleError(entry, scenario) {
  const url = entry.url ?? '';
  if (entry.text.includes('404') && ['/entry/identity', '/api/panel/bootstrap'].some((p) => url.includes(p))) {
    return 'the loopback console answers 404 by design';
  }
  if (scenario === 'identity-failure' && entry.text.includes('500') && url.includes('/entry/identity')) {
    return 'the identity failure is the state under test';
  }
  return null;
}

async function runScenario(name, { identityStatus, sabotage, terminal, assertions: buildAssertions }) {
  fixture.identityStatus = identityStatus;
  fixture.unhandled = [];
  const context = await browser.newContext({
    viewport: { width: 1280, height: 900 },
    colorScheme: 'light',
    reducedMotion: 'no-preference'
  });
  const consoleErrors = [];
  const pageErrors = [];
  const httpFailures = [];
  try {
    const page = await context.newPage();
    page.on('console', (message) => {
      if (message.type() !== 'error') return;
      consoleErrors.push({ text: message.text(), url: message.location()?.url ?? null });
    });
    page.on('pageerror', (error) => pageErrors.push(String(error.message ?? error)));
    page.on('response', (response) => {
      if (response.status() >= 400) httpFailures.push(`${response.status()} ${response.url()}`);
    });
    await page.addInitScript(timelineScript);
    if (sabotage) await page.addInitScript(wasmSabotageScript);

    const startedAt = Date.now();
    await page.goto(base + '/', { waitUntil: 'domcontentloaded', timeout: 60_000 });
    await page.waitForFunction(
      (names) => names.some((wanted) => window.__bootProbe?.events.some((event) => event.name === wanted)),
      terminal,
      { timeout: 30_000 }
    );
    // Let the page settle so a panel that later flips back to "Checking…" or blank is caught.
    await page.waitForTimeout(1000);

    const inPage = await page.evaluate(() => {
      const main = document.querySelector('main');
      const alert = document.querySelector('[role="alert"]');
      const details = document.querySelector('details');
      const styleOf = (element) => {
        if (!element) return null;
        const style = getComputedStyle(element);
        const rect = element.getBoundingClientRect();
        return {
          display: style.display,
          visibility: style.visibility,
          opacity: style.opacity,
          fontSize: style.fontSize,
          width: Math.round(rect.width),
          height: Math.round(rect.height)
        };
      };
      return {
        probe: window.__bootProbe,
        title: document.title,
        bodyText: document.body.innerText,
        mainText: main?.innerText ?? null,
        alertText: alert?.innerText ?? null,
        alertStyle: styleOf(alert),
        mainStyle: styleOf(main),
        headings: [...document.querySelectorAll('h1')].map((element) => element.textContent.trim()),
        statuses: [...document.querySelectorAll('[role="status"]')].map((element) => element.textContent.trim()),
        buttons: [...document.querySelectorAll('button')].map((element) => element.textContent.trim()),
        details: details
          ? { summary: details.querySelector('summary')?.textContent.trim() ?? null, text: details.textContent }
          : null,
        rootChildren: document.getElementById('root')?.childElementCount ?? null,
        rootTextLength: document.getElementById('root')?.innerText.length ?? 0
      };
    });
    const elapsedMs = Date.now() - startedAt;
    const screenshot = path.join(OUT, `${name}.png`);
    await page.screenshot({ path: screenshot });

    const events = inPage.probe?.events ?? [];
    const at = (eventName) => events.find((event) => event.name === eventName) ?? null;
    const assertions = [];
    buildAssertions({ assertions, events, at, inPage, consoleErrors, pageErrors, elapsedMs });

    const excused = consoleErrors.map((entry) => ({ ...entry, excused: excuseConsoleError(entry, name) }));
    const unexcused = excused.filter((entry) => entry.excused === null);
    const unhandledRejections = [
      ...consoleErrors.filter((entry) => /Uncaught \(in promise\)|unhandled/i.test(entry.text)).map((entry) => entry.text),
      ...pageErrors
    ];
    const result = {
      pass: assertions.every((entry) => entry.pass),
      elapsedMs,
      timeline: { t0: inPage.probe?.t0 ?? null, events },
      assertions,
      consoleErrors: excused,
      unexcusedConsoleErrors: unexcused,
      pageErrors,
      unhandledRejections,
      httpFailures,
      unhandledRequests: fixture.unhandled,
      live: {
        title: inPage.title,
        headings: inPage.headings,
        statuses: inPage.statuses,
        buttons: inPage.buttons,
        alertText: inPage.alertText,
        alertStyle: inPage.alertStyle,
        mainStyle: inPage.mainStyle,
        details: inPage.details,
        rootChildren: inPage.rootChildren,
        rootTextLength: inPage.rootTextLength,
        bodyTextLength: inPage.bodyText.length
      },
      screenshot
    };
    if (name === 'normal') {
      const shell = at('boot-shell');
      const identity = at('identity-check');
      const content = at('app-content');
      result.deltas = {
        shellToIdentityMs: shell && identity ? Math.round((identity.t - shell.t) * 10) / 10 : null,
        identityToContentMs: identity && content ? Math.round((content.t - identity.t) * 10) / 10 : null,
        shellToContentMs: shell && content ? Math.round((content.t - shell.t) * 10) / 10 : null
      };
    }
    if (name === 'wasm-failure') result.sabotageCalls = inPage.probe?.sabotageCalls ?? 0;
    report.scenarios[name] = result;
    report.summary[name] = result.pass ? 'PASS' : 'FAIL';
    console.log(`boot-probe: ${name}: ${result.pass ? 'PASS' : 'FAIL'} (${elapsedMs} ms)`);
    for (const event of events) console.log(`boot-probe:   ${event.t} ms  ${event.name}${event.detail ? ` ${JSON.stringify(event.detail)}` : ''}`);
    for (const assertion of assertions) {
      console.log(`boot-probe:   ${assertion.pass ? 'ok  ' : 'FAIL'} ${assertion.name}${assertion.detail ? ` — ${JSON.stringify(assertion.detail)}` : ''}`);
    }
    if (result.deltas) console.log(`boot-probe:   deltas ${JSON.stringify(result.deltas)}`);
    for (const entry of unexcused) console.log(`boot-probe:   console error: ${entry.text} (${entry.url ?? 'no url'})`);
    for (const line of unhandledRejections) console.log(`boot-probe:   UNHANDLED: ${line}`);
    return result;
  } finally {
    await context.close();
  }
}

try {
  await mkdir(OUT, { recursive: true });
  await mkdir(path.dirname(JSON_OUT), { recursive: true });

  await runScenario('normal', {
    identityStatus: 404,
    sabotage: false,
    terminal: ['app-content'],
    assertions({ assertions, events, at, inPage, consoleErrors, pageErrors }) {
      const shell = at('boot-shell');
      const identity = at('identity-check');
      const content = at('app-content');
      check(assertions, 'boot shell observed', shell !== null, shell);
      check(assertions, 'identity check observed', identity !== null, identity);
      check(assertions, 'app content observed', content !== null, content);
      check(assertions, 'boot shell painted before the identity check', shell !== null && identity !== null && shell.t < identity.t,
        shell && identity ? { shellMs: shell.t, identityMs: identity.t } : null);
      check(assertions, 'identity check resolved before the app content', identity !== null && content !== null && identity.t < content.t,
        identity && content ? { identityMs: identity.t, contentMs: content.t } : null);
      check(assertions, 'boot shell painted before the app content', shell !== null && content !== null && shell.t < content.t,
        shell && content ? { shellMs: shell.t, contentMs: content.t } : null);
      check(assertions, 'boot shell carried aria-busy, the heading and role=status',
        shell?.detail?.ariaBusy === 'true' && shell.detail.heading.includes('Summrise console') && shell.detail.status.some((line) => line.includes('Starting the console')),
        shell?.detail ?? null);
      check(assertions, 'boot shell is gone once the app paints',
        !inPage.statuses.some((line) => line.includes('Starting the console')), inPage.statuses);
      check(assertions, 'the app painted real content, not a blank tab',
        inPage.rootTextLength > 0 && inPage.headings.includes('Sign in to the console'),
        { rootTextLength: inPage.rootTextLength, headings: inPage.headings });
      check(assertions, 'no page errors', pageErrors.length === 0, pageErrors);
      check(assertions, 'no unhandled promise rejections',
        !consoleErrors.some((entry) => /Uncaught \(in promise\)|unhandled/i.test(entry.text)), consoleErrors);
    }
  });

  await runScenario('identity-failure', {
    identityStatus: 500,
    sabotage: false,
    terminal: ['identity-blocked'],
    assertions({ assertions, at, inPage, consoleErrors, pageErrors }) {
      const shell = at('boot-shell');
      const identity = at('identity-check');
      const blocked = at('identity-blocked');
      const alertText = inPage.alertText ?? '';
      check(assertions, 'boot shell observed', shell !== null, shell);
      check(assertions, 'the page did show "Checking this door’s identity…"', identity !== null, identity);
      check(assertions, 'blocked panel observed', blocked !== null, blocked);
      check(assertions, 'blocked panel is a visible alert',
        inPage.alertStyle !== null && inPage.alertStyle.display !== 'none' && inPage.alertStyle.visibility !== 'hidden'
          && inPage.alertStyle.opacity !== '0' && inPage.alertStyle.width > 0 && inPage.alertStyle.height > 0,
        inPage.alertStyle);
      check(assertions, 'blocked panel names entry_identity_unavailable', alertText.includes('entry_identity_unavailable'), alertText.slice(0, 300));
      check(assertions, 'blocked panel says what to do next',
        alertText.includes('Check that you are on the address and network you meant'), alertText.slice(0, 300));
      check(assertions, 'the page is not stuck on "Checking…"',
        !inPage.statuses.some((line) => line.includes('Checking this door')), inPage.statuses);
      check(assertions, 'the page is not blank',
        inPage.rootTextLength > 0 && (inPage.mainText ?? '').trim().length > 40,
        { rootTextLength: inPage.rootTextLength, mainTextLength: (inPage.mainText ?? '').trim().length });
      check(assertions, 'blocked panel has a heading and readable text size',
        inPage.headings.length > 0 && inPage.alertStyle !== null && Number.parseFloat(inPage.alertStyle.fontSize) >= 12,
        { headings: inPage.headings, fontSize: inPage.alertStyle?.fontSize ?? null });
      check(assertions, 'no page errors', pageErrors.length === 0, pageErrors);
      check(assertions, 'no unhandled promise rejections',
        !consoleErrors.some((entry) => /Uncaught \(in promise\)|unhandled/i.test(entry.text)), consoleErrors);
    }
  });

  await runScenario('wasm-failure', {
    identityStatus: 404,
    sabotage: true,
    terminal: ['wasm-failure'],
    assertions({ assertions, at, inPage, consoleErrors, pageErrors }) {
      const shell = at('boot-shell');
      const identity = at('identity-check');
      const failure = at('wasm-failure');
      const sabotageCalls = inPage.probe?.sabotageCalls ?? 0;
      const alertText = inPage.alertText ?? '';
      check(assertions, 'boot shell observed before the failure', shell !== null, shell);
      check(assertions, 'the wasm break was actually reached', sabotageCalls > 0, { sabotageCalls });
      check(assertions, 'wasm failure panel observed', failure !== null, failure);
      check(assertions, 'wasm failure panel is a visible alert',
        inPage.alertStyle !== null && inPage.alertStyle.display !== 'none' && inPage.alertStyle.visibility !== 'hidden'
          && inPage.alertStyle.opacity !== '0' && inPage.alertStyle.width > 0 && inPage.alertStyle.height > 0,
        inPage.alertStyle);
      check(assertions, 'the panel says the console could not start',
        alertText.includes('The console could not start'), alertText.slice(0, 300));
      check(assertions, 'the panel offers the Reload action',
        inPage.buttons.some((label) => label === 'Reload'), inPage.buttons);
      check(assertions, 'the technical detail is a disclosure with the real cause',
        inPage.details !== null && inPage.details.summary === 'Technical detail'
          && inPage.details.text.includes('disabled on purpose'), inPage.details);
      check(assertions, 'the identity gate was never reached', identity === null, identity);
      check(assertions, 'the page is not blank',
        inPage.rootTextLength > 0 && (inPage.mainText ?? '').trim().length > 40,
        { rootTextLength: inPage.rootTextLength, mainTextLength: (inPage.mainText ?? '').trim().length });
      check(assertions, 'no page errors', pageErrors.length === 0, pageErrors);
      check(assertions, 'no unhandled promise rejections',
        !consoleErrors.some((entry) => /Uncaught \(in promise\)|unhandled/i.test(entry.text)), consoleErrors);
    }
  });
} finally {
  await browser.close();
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}

await writeFile(JSON_OUT, JSON.stringify(report, null, 2) + '\n');
console.log(`boot-probe: evidence in ${JSON_OUT}`);
console.log(`boot-probe: screenshots in ${OUT}`);
const failed = Object.entries(report.summary).filter(([, status]) => status !== 'PASS');
console.log(`boot-probe: ${failed.length === 0 ? 'PASS' : 'FAIL'} — ${Object.entries(report.summary).map(([name, status]) => `${name} ${status}`).join(', ')}`);
process.exitCode = failed.length === 0 ? 0 : 1;
