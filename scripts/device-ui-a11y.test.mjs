import test from 'node:test';
import assert from 'node:assert/strict';
import * as audit from './device-ui-a11y.mjs';
import { browserProfileRoot, browserSharedMemoryArgs, browserCandidates } from './device-ui-browser.mjs';
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

// A LISTED PAGE TARGET IS NOT YET A USABLE BROWSER. The port file is written before the HTTP
// endpoint accepts connections, and on a loaded runner the endpoint can refuse or reset them for
// tens of seconds. F05's `DevTools list fetch failed` was exactly that after 30 s, and nothing in
// the report could tell it apart from a broken browser. The endpoint's own readiness answer is
// /json/version: ask that first and only then the target list, and record every failed attempt so
// the timeout carries a stable CDP_TARGET_UNAVAILABLE signature plus its last exact reason.
function describeFetchError(error) {
  const cause = error?.cause?.code || error?.cause?.errors?.[0]?.code;
  return `${error?.name || 'Error'}: ${error?.message || String(error)}${cause ? ` (${cause})` : ''}`;
}

async function waitForPageTarget({
  port, deadlineMs = 60000, fetchImpl = fetch, now = Date.now, sleep = delay,
  requestTimeoutMs = 5000, abort = () => null,
}) {
  const started = now();
  let attempts = 0;
  let lastError = null;
  while (now() - started < deadlineMs) {
    attempts += 1;
    try {
      const version = await fetchImpl(`http://127.0.0.1:${port}/json/version`, { signal: AbortSignal.timeout(requestTimeoutMs) });
      if (!version.ok) throw new Error(`/json/version answered HTTP ${version.status}`);
      await version.json();
      const listed = await (await fetchImpl(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(requestTimeoutMs) })).json();
      const targets = Array.isArray(listed) ? listed : [];
      const target = targets.find(item => item.type === 'page' && item.webSocketDebuggerUrl);
      if (target) return { target, attempts, elapsedMs: now() - started };
      lastError = `no page target with a websocket url (${targets.length} targets listed)`;
    } catch (error) {
      lastError = describeFetchError(error);
    }
    const stopped = abort();
    if (stopped) { lastError = stopped; break; }
    await sleep(Math.min(250 * attempts, 1000));
  }
  const elapsedMs = now() - started;
  const error = new Error(`CDP_TARGET_UNAVAILABLE attempts=${attempts} elapsed_ms=${elapsedMs} port=${port} last=${lastError}`);
  error.code = 'CDP_TARGET_UNAVAILABLE';
  error.diagnostics = { port, attempts, elapsedMs, lastError };
  throw error;
}

// THE PORT FILE IS WRITTEN AFTER IT IS CREATED. `existsSync` can be true while the first line is
// still empty, and `Number('')` is 0: the run then polls http://127.0.0.1:0 until the whole
// deadline is gone. That is exactly the `port=0 ... ECONNREFUSED` failure the 2026-12-09 main run
// (device core, job 148070196265) recorded after the 60 s existence wait. Re-read until the file
// names a usable port, bounded by the same deadline, and keep the last raw content so a real
// browser failure stays attributable.
async function readDebuggingPort(portFile, {
  deadlineMs = 10000, now = Date.now, sleep = delay,
  read = () => readFileSync(portFile, 'utf8'), abort = () => null,
} = {}) {
  const started = now();
  let last = 'nothing read yet';
  while (now() - started < deadlineMs) {
    try {
      last = String(read());
      const port = Number.parseInt(last.split('\n')[0], 10);
      if (Number.isInteger(port) && port > 0 && port <= 65535) return port;
    } catch (error) {
      last = describeFetchError(error);
    }
    const stopped = abort();
    if (stopped) { last = stopped; break; }
    await sleep(25);
  }
  throw new Error(`DevToolsActivePort did not name a usable debugging port within ${deadlineMs} ms (last ${JSON.stringify(last.slice(0, 120))})`);
}

// A DEADLOCK GUARD, NOT A LATENCY ASSERTION. The port file is Chrome's own readiness witness, but
// publishing it pages in a few hundred megabytes of browser and builds the profile: on a cold,
// IO-starved runner that has exceeded a minute here (the 2026-12-10 gate run failed at exactly the
// old 60 s bound, while a warm launch publishes in 164 ms). F01's fixed 10 s shutdown deadline had
// the same shape and became an adaptive 60-120 s bound. Keep one generous bound, abort as soon as
// the browser is gone, and never let the wait itself be the thing that fails a healthy browser.
const PORT_WAIT_MS = 180_000;

async function waitForDebuggingPortFile({
  portFile, deadlineMs = PORT_WAIT_MS, exists = existsSync, now = Date.now, sleep = delay,
  abort = () => null,
}) {
  const started = now();
  let polls = 0;
  while (now() - started < deadlineMs) {
    if (exists(portFile)) return { elapsedMs: now() - started, polls: polls + 1 };
    const stopped = abort();
    if (stopped) {
      throw new Error(`Chromium stopped before publishing its debugging port: ${stopped} after ${now() - started} ms`);
    }
    polls += 1;
    await sleep(Math.min(50 * (1 + Math.floor(polls / 20)), 500));
  }
  throw new Error(`Chromium did not publish its debugging port within ${deadlineMs} ms (waited ${now() - started} ms, ${polls} polls)`);
}

// Actual Chromium and a data URL exercise serialized capture, without a server or product fixture.
// The owned output root is supplied by the caller; temporary profiles are retained for inspection.
// CHROME selects the binary (an explicit existing path is taken at its word); DEVICE_UI_A11Y_TEST_OUT
// selects the profile parent, which is worth pointing at a tmpfs on an IO-starved host.
function chromeWorks(command) {
  // THE VERSION PROBE CAN LOSE A TIMEOUT, NOT A BROWSER. `chrome --version` is a real spawn that
  // pages the binary in from disk; on an IO-starved host one 5 s timeout used to mark a working
  // Chromium as missing. Retry a few times with a longer timeout before believing the failure.
  for (let attempt = 0; attempt < 3; attempt++) {
    if (spawnSync(command, ['--version'], { encoding: 'utf8', timeout: 15000 }).status === 0) return true;
  }
  return false;
}

async function captureInChrome(markup, { loopback = false, expression = `(${audit.captureDeviceUiSnapshot.toString()})()` } = {}) {
  const explicit = process.env.CHROME;
  // The same resolution the driver uses: an explicit CHROME wins, then the newest intact
  // Playwright Chromium, then the PATH names. The corrupted system Chrome is not first anymore.
  // Only the candidate source changes: the probe below keeps main's semantics (an explicit
  // existing path is taken at its word, everything else goes through chromeWorks' 3x15s retry),
  // not the staged single 5s probe.
  const chrome = browserCandidates()
    .find(command => command && ((command === explicit && existsSync(command)) || chromeWorks(command)));
  assert.ok(chrome, 'Chromium is required for serialized DOM capture regression');
  // An owned output root (artifact) stays authoritative; otherwise the roomiest tmpfs wins.
  const profileRoot = process.env.DEVICE_UI_A11Y_TEST_OUT || browserProfileRoot();
  const profile = mkdtempSync(join(profileRoot, 'a11y-capture-'));
  const html = `<!doctype html><html><head><meta charset="utf-8"><style>body{margin:0;color:#000;background:#fff;font:13px sans-serif} .secondary,footer{font-size:12px} .secondary *{font-size:inherit}</style></head><body>${markup}</body></html>`;
  // stderr is kept (a bounded tail) rather than discarded: a CDP timeout with no browser log is
  // what made F05 unattributable. The pipe is drained on every chunk so Chrome never blocks on it.
  const browser = spawn(chrome, ['--headless=new', '--no-sandbox', '--disable-gpu', '--no-zygote', ...browserSharedMemoryArgs(profileRoot), '--disable-background-networking', '--disable-component-update', '--no-first-run', '--no-default-browser-check', '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
  let stderrTail = '';
  browser.stderr.setEncoding('utf8');
  browser.stderr.on('data', chunk => { stderrTail = (stderrTail + chunk).slice(-4000); });
  const exited = new Promise(resolve => browser.once('exit', resolve));
  let socket, server;
  try {
    const portFile = join(profile, 'DevToolsActivePort');
    // CHROME'S FIRST LAUNCH IS SLOW ON A SHARED RUNNER. The port file appears once the browser
    // has built its caches, and on an IO-starved machine that can take far longer than the
    // original half-second budget. WaitForDebuggingPortFile owns the generous bound, the backoff,
    // the early exit when the browser is gone, and the failure text that says which happened.
    try {
      await waitForDebuggingPortFile({
        portFile,
        abort: () => browser.exitCode === null ? null : `exit code ${browser.exitCode}`,
      });
    } catch (error) {
      assert.fail(`${error.message} chrome_exit=${browser.exitCode ?? 'running'} stderr_tail=${JSON.stringify(stderrTail.slice(-1000))}`);
    }
    let port;
    try {
      port = await readDebuggingPort(portFile, {
        abort: () => browser.exitCode === null ? null : `Chromium exited with code ${browser.exitCode}`,
      });
    } catch (error) {
      assert.fail(error.message);
    }
    // THE PORT FILE IS WRITTEN BEFORE THE HTTP ENDPOINT ACCEPTS, AND THE FIRST LIST CAN COME BACK
    // WITHOUT A PAGE TARGET OR FAIL MID-FETCH ON A LOADED RUNNER. Both are the browser still
    // coming up, not a broken browser: waitForPageTarget keeps the bounded retry, witnesses
    // /json/version before trusting the list, and names the exact reason on failure. A browser
    // that exited stops the wait instead of burning the whole budget.
    let target;
    try {
      ({ target } = await waitForPageTarget({
        port,
        abort: () => browser.exitCode === null ? null : `Chromium exited with code ${browser.exitCode}`,
      }));
    } catch (error) {
      assert.fail(`${error.message} chrome_exit=${browser.exitCode ?? 'running'} stderr_tail=${JSON.stringify(stderrTail.slice(-2000))}`);
    }
    // Attaching is the other loaded-runner flake: a socket can open late or error once before the
    // DevTools endpoint settles. Bound the attempts, back off, and keep the final error specific.
    for (let attempt = 0; !socket; attempt++) {
      const candidate = new WebSocket(target.webSocketDebuggerUrl);
      try {
        await new Promise((resolve, reject) => {
          const timer = setTimeout(() => reject(new Error('attach timed out')), 10000);
          candidate.onopen = () => { clearTimeout(timer); resolve(); };
          candidate.onerror = () => { clearTimeout(timer); reject(new Error('attach socket error')); };
        });
        socket = candidate;
      } catch (error) {
        candidate.close();
        if (attempt >= 2) throw new Error(`Chromium websocket did not attach after 3 attempts (${error.message})`);
        await delay(250 * (attempt + 1));
      }
    }
    let next = 0;
    const pending = new Map();
    socket.onmessage = event => {
      const message = JSON.parse(event.data);
      const request = pending.get(message.id);
      if (!request) return;
      pending.delete(message.id); clearTimeout(request.timer);
      if (message.error) request.reject(new Error('Chromium rejected capture protocol command'));
      else request.resolve(message.result);
    };
    const send = (method, params = {}) => new Promise((resolve, reject) => {
      const id = ++next;
      const timer = setTimeout(() => { pending.delete(id); reject(new Error(`Chromium timed out during ${method}`)); }, 10000);
      pending.set(id, { resolve, reject, timer });
      socket.send(JSON.stringify({ id, method, params }));
    });
    let documentUrl = `data:text/html;charset=utf-8,${encodeURIComponent(html)}`;
    if (loopback) {
      server = createServer((request, response) => {
        response.setHeader('content-type', 'text/html; charset=utf-8'); response.end(html);
      });
      await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
      documentUrl = 'http://127.0.0.1:' + server.address().port + '/';
    }
    await send('Page.enable');
    await send('Page.navigate', { url: documentUrl });
    let ready = false;
    for (let attempt = 0; attempt < 100; attempt++) {
      const response = await send('Runtime.evaluate', { expression: `location.href === ${JSON.stringify(documentUrl)} && document.readyState === 'complete'`, returnByValue: true });
      if (response.result.value === true) { ready = true; break; }
      await delay(20);
    }
    assert.ok(ready, 'Owned capture document must finish loading');
    const response = await send('Runtime.evaluate', { expression, returnByValue: true });
    assert.equal(response.exceptionDetails, undefined, 'Serialized capture must evaluate without module closure dependencies');
    return response.result.value;
  } finally {
    socket?.close(); browser.kill();
    await Promise.race([exited, delay(3000, undefined, { ref: false })]);
    // A browser that ignored SIGTERM would outlive the run and poison the next case: escalate
    // once, still bounded, and only after the graceful attempt had its full window.
    if (browser.exitCode === null) {
      browser.kill('SIGKILL');
      await Promise.race([exited, delay(1000, undefined, { ref: false })]);
    }
    browser.stderr.destroy();
    if (server) {
      server.closeAllConnections();
      await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    }
  }
}

test('the debugging port is re-read until Chromium finishes writing it', async () => {
  const portFile = join(mkdtempSync(join(tmpdir(), 'a11y-port-')), 'DevToolsActivePort');
  // The file exists before its first line does: an immediate read sees '' and Number('') is 0.
  writeFileSync(portFile, '');
  const contents = ['', '9222\n/devtools/browser/owned'];
  let reads = 0;
  const port = await readDebuggingPort(portFile, {
    deadlineMs: 1000,
    read: () => contents[Math.min(reads++, contents.length - 1)],
    sleep: async () => {},
  });
  assert.equal(port, 9222, 'an empty first read is retried, never taken as port 0');
  assert.ok(reads >= 2, `the file was read again (${reads} reads)`);
});

test('a debugging port that never appears fails closed with the last content', async () => {
  const portFile = join(mkdtempSync(join(tmpdir(), 'a11y-port-')), 'DevToolsActivePort');
  writeFileSync(portFile, '');
  await assert.rejects(
    readDebuggingPort(portFile, { deadlineMs: 30, sleep: async () => {} }),
    /DevToolsActivePort did not name a usable debugging port within 30 ms \(last ""\)/,
  );
});

test('a cold browser may take longer than the old minute to publish its port', async () => {
  // The virtual clock reaches 90 s before the file appears: the previous 60 s bound failed here.
  let nowMs = 0;
  const result = await waitForDebuggingPortFile({
    portFile: 'unused',
    exists: () => nowMs >= 90_000,
    now: () => nowMs,
    sleep: async ms => { nowMs += ms; },
  });
  assert.ok(result.elapsedMs >= 90_000, `the wait survived ${result.elapsedMs} ms`);
});

test('a browser that exits stops the port wait at once, naming the exit', async () => {
  await assert.rejects(waitForDebuggingPortFile({
    portFile: 'unused', exists: () => false, now: () => 0, sleep: async () => {},
    abort: () => 'exit code 9',
  }), /Chromium stopped before publishing its debugging port: exit code 9 after 0 ms/);
});

test('a port that never appears fails closed naming the bound and the wait', async () => {
  let nowMs = 0;
  await assert.rejects(waitForDebuggingPortFile({
    portFile: 'unused', exists: () => false, deadlineMs: 1_000,
    now: () => nowMs, sleep: async ms => { nowMs += ms; },
  }), /Chromium did not publish its debugging port within 1000 ms \(waited \d+ ms, \d+ polls\)/);
});


test('serialized DOM capture inherits secondary context while critical roles stay key', async () => {
  const s = await captureInChrome(`<main><div data-text-role="meta" class="secondary">release <span>version</span><span role="status">live</span><div role="alert"><span>alert</span></div><button><span>action</span></button><details open><summary><span>evidence</span></summary></details><div class="receipt"><span>receipt</span></div><div class="effects"><span>effect</span></div></div><p data-text-role="meta" class="secondary"><span>explanation</span></p><footer><span>footer <kbd>f</kbd></span><div><span>nested footer</span></div></footer><small><span>small context</span></small><p>main state</p></main>`);
  assert.equal(s.captureError, undefined);
  const category = suffix => s.texts.find(t => t.selector.endsWith(suffix))?.category;
  const root = 'main:nth-of-type(1)';
  assert.equal(category(`${root}>div:nth-of-type(1)`), 'meta', 'release container text is secondary');
  assert.equal(category(`${root}>div:nth-of-type(1)>span:nth-of-type(1)`), 'meta', 'version inherits explicit secondary context');
  assert.equal(category(`${root}>p:nth-of-type(1)>span:nth-of-type(1)`), 'meta', 'explanatory context is secondary');
  assert.equal(category('footer:nth-of-type(1)>span:nth-of-type(1)>kbd:nth-of-type(1)'), 'meta', 'keyboard hint inherits footer semantics');
  assert.equal(category('footer:nth-of-type(1)>div:nth-of-type(1)>span:nth-of-type(1)'), 'meta', 'footer semantics traverse intermediate containers');
  assert.equal(category('small:nth-of-type(1)>span:nth-of-type(1)'), 'meta', 'small descendants inherit metadata semantics');
  for (const suffix of ['span:nth-of-type(2)', 'div:nth-of-type(1)>span:nth-of-type(1)', 'button:nth-of-type(1)>span:nth-of-type(1)', 'details:nth-of-type(1)>summary:nth-of-type(1)>span:nth-of-type(1)', 'div:nth-of-type(2)>span:nth-of-type(1)', 'div:nth-of-type(3)>span:nth-of-type(1)']) {
    assert.equal(category(`${root}>div:nth-of-type(1)>${suffix}`), 'key', `critical descendant ${suffix} overrides secondary context`);
  }
  assert.equal(category(`${root}>p:nth-of-type(2)`), 'key', 'ordinary body text keeps the stricter policy');
  const serialized = JSON.stringify(s);
  for (const payload of ['explanation', 'nested footer', 'main state']) assert.equal(serialized.includes(payload), false, 'capture must remain sanitized');
  const checked = check(s);
  assert.equal(checked.failures.filter(f => f.check === 'key-text-size').length, 6, 'all six critical descendants still fail at 12px');
});

test('serialized DOM capture rejects clipped closed native navigation', async t => {
  // Real native closed disclosure and actual serialized capture/policy. This is extractor
  // infrastructure evidence, not a replacement for the Rust renderer's 45-case acceptance.
  const observations = [];
  for (const [name, navStyle, linkStyle, ancestorStyle] of [
    ['unclipped', '', '', ''],
    ['nav-inset-100', 'clip-path:inset(100%)', '', ''],
    ['link-circle-zero', '', 'clip-path:circle(0px)', ''],
    ['ancestor-legacy-clip', '', '', 'position:absolute;clip:rect(0px,1px,1px,0px)'],
  ]) {
    const s = await captureInChrome(`<a class="device-skip" href="#main">Skip</a><div style="${ancestorStyle}"><details class="local-mobile-menu"><summary style="min-height:40px">Menu</summary><nav class="local-nav" aria-label="Local navigation" style="${navStyle}"><a href="/panel" style="${linkStyle}">This machine</a><a href="/activity" aria-current="page">Activity</a></nav></details></div><main id="main" tabindex="-1"><p>Capture regression</p></main>`, { loopback: true });
    assert.equal(s.captureError, undefined, 'actual extractor must finish');
    const menu = s.navigationMenus[0];
    assert.equal(menu?.open, false, 'capture must not open the native disclosure');
    assert.deepEqual(s.nav, [], 'native-closed links cannot become visible navigation evidence');
    assert.deepEqual(menu.ownedNavigation.links.map(link => [link.path, link.current, link.visible]),
      [['/panel', false, false], ['/activity', true, false]], 'real origin/routes/current facts must reach the checker');
    const unclipped = menu.ownedNavigation.availability.unclipped
      && menu.ownedNavigation.links.every(link => link.availability.unclipped);
    const refused = has(check(s, { expectedRoute: '/activity' }), 'navigation');
    observations.push({ name, unclipped, refused });
    t.diagnostic(JSON.stringify({ name, unclipped, refused, nativeClosed: !menu.open }));
    // Collect all actual scenarios before asserting, so RED preserves each bad extraction.
  }
  assert.deepEqual(observations, [
    { name: 'unclipped', unclipped: true, refused: false },
    { name: 'nav-inset-100', unclipped: false, refused: true },
    { name: 'link-circle-zero', unclipped: false, refused: true },
    { name: 'ancestor-legacy-clip', unclipped: false, refused: true },
  ]);
});

test('closed native mobile navigation is a disclosure contract, never visible links', () => {
  const s = closedMenuSnapshot();
  const result = check(s, { expectedRoute: '/activity' });
  assert.equal(has(result, 'navigation'), false, 'a named native disclosure can expose navigation after opening');
  assert.equal(result.metrics.navigationMode, 'closed-native-menu');
  for (const key of ['ownsNav', 'summaryVisible', 'summaryNamed', 'summaryKeyboard']) {
    const bad = structuredClone(s); bad.navigationMenus[0][key] = false;
    assert.equal(has(check(bad), 'navigation'), true, key + ' must be verified');
  }
  const openWithoutLinks = structuredClone(s); openWithoutLinks.navigationMenus[0].open = true;
  assert.equal(has(check(openWithoutLinks), 'navigation'), true, 'opened disclosure must expose actual visible links');
  s.navigationMenus[0].summaryHeight = 31.99;
  assert.equal(has(check(s), 'navigation'), true, 'the disclosure keeps the 32px target minimum');
});

function closedMenuSnapshot() {
  const s = snapshot(); s.nav = [];
  s.navigationMenus = [{ selector: 'details:nth-of-type(1)', open: false, ownsNav: true,
    summaryVisible: true, summaryNamed: true, summaryKeyboard: true, summaryHeight: 40,
    ownedNavigation: { named: true, availability: availableNavigation(), links: [
      { path: '/panel', current: false, named: true, keyboard: true, visible: false, availability: availableNavigation() },
      { path: '/activity', current: true, named: true, keyboard: true, visible: false, availability: availableNavigation() },
    ] } }];
  return s;
}
function availableNavigation() {
  return { displayed: true, visibility: true, unhidden: true, uninert: true, ariaExposed: true,
    painted: true, unclipped: true, contentVisible: true, noOtherClosedDisclosure: true };
}

test('closed native menus reject empty owned routes and the wrong current route', () => {
  const empty = closedMenuSnapshot(); empty.navigationMenus[0].ownedNavigation.links = [];
  assert.equal(has(check(empty, { expectedRoute: '/activity' }), 'navigation'), true, 'a valid summary cannot substitute for actual owned links');
  assert.equal(has(check(closedMenuSnapshot(), { expectedRoute: '/panel' }), 'navigation'), true, 'closed fixture must check its own expected route');
  const duplicate = closedMenuSnapshot(); duplicate.navigationMenus[0].ownedNavigation.links[0].path = '/activity';
  assert.equal(has(check(duplicate), 'navigation'), true, 'both distinct local routes are required while closed');
  const twoCurrent = closedMenuSnapshot(); twoCurrent.navigationMenus[0].ownedNavigation.links[0].current = true;
  assert.equal(has(check(twoCurrent), 'navigation'), true, 'closed links retain exactly one current route');
});

test('closed native menus reject independent concealment and unusable owned links', () => {
  // The approved phone layout intentionally sets `display:none` on a CLOSED menu's owned nav so
  // its links are not phantom hit targets (panel.rs FINAL_PHONE_APP_BAR / 60866498). That single
  // fact is the only closed-menu exception; an OPEN menu still rejects it, and every other
  // concealment fact stays fail-closed in both states.
  for (const owner of ['nav', 'link']) for (const key of Object.keys(availableNavigation())) {
    const s = closedMenuSnapshot(), nav = s.navigationMenus[0].ownedNavigation;
    (owner === 'nav' ? nav : nav.links[0]).availability[key] = false;
    const expected = key === 'displayed' ? false : true;
    assert.equal(has(check(s), 'navigation'), expected, owner + ' closed availability: ' + key);
    if (key === 'displayed') {
      const opened = structuredClone(s); opened.navigationMenus[0].open = true;
      for (const link of opened.navigationMenus[0].ownedNavigation.links) link.visible = true;
      assert.equal(has(check(opened), 'navigation'), true, 'an OPEN menu may not hide its owned nav');
    }
  }
  for (const key of ['named', 'keyboard']) {
    const s = closedMenuSnapshot(); s.navigationMenus[0].ownedNavigation.links[0][key] = false;
    assert.equal(has(check(s), 'navigation'), true, 'closed link ' + key + ' is required');
  }
  const malformed = closedMenuSnapshot(); delete malformed.navigationMenus[0].ownedNavigation.links[0].availability;
  assert.equal(has(check(malformed), 'snapshot'), true, 'missing capture facts must fail closed');
});

test('navigation checks exact active route and rejects hidden or nonkeyboard links', () => {
  assert.equal(has(check(snapshot(), { expectedRoute: '/activity' }), 'navigation'), false);
  assert.equal(has(check(snapshot(), { expectedRoute: '/panel' }), 'navigation'), true, 'one current route is insufficient if it is the wrong page');
  for (const key of ['named', 'keyboard', 'visible']) {
    const s = snapshot(); s.nav[0].links[0][key] = false;
    assert.equal(has(check(s), 'navigation'), true, key + ' must remain required');
  }
  const noNavigation = snapshot(); noNavigation.nav = [];
  assert.equal(has(check(noNavigation), 'navigation'), true, 'arbitrary missing or hidden navigation is not a disclosure');
  const malformed = snapshot(); malformed.navigationMenus = [{ open: false }];
  assert.equal(has(check(malformed), 'snapshot'), true, 'disclosure facts fail closed');
});

test('metadata font lower bound remains enforced after semantic classification', () => {
  const s = snapshot(); s.texts[0].category = 'meta'; s.texts[0].fontSize = 11.99;
  assert.equal(has(check(s), 'meta-text-size'), true);
});

// These are raw checker inputs, never a DOM substitute or browser/Windows evidence.
const layer = (backgroundColor = 'rgb(255, 255, 255)', opacity = 1) => ({ backgroundColor, opacity, backgroundImage: 'none' });
const text = (color = 'rgb(0, 0, 0)', layers = [layer()]) => ({ selector: 'body:nth-of-type(1)>p:nth-of-type(1)', fontSize: 13, category: 'key', color, layers });
function snapshot() {
  return {
    schemaVersion: 1, viewport: { width: 390, height: 900, scale: 1 },
    document: { scrollWidth: 390, clientWidth: 390, bodyScrollWidth: 390 },
    media: { forcedColors: false, reducedMotion: false },
    headings: [], landmarks: [{ selector: 'main:nth-of-type(1)', kind: 'main' }],
    nav: [{ selector: 'nav:nth-of-type(1)', kind: 'desktop', named: true, links: [{ path: '/activity', current: true, named: true, keyboard: true, visible: true }, { path: '/panel', current: false, named: true, keyboard: true, visible: true }] }],
    navigationMenus: [],
    // R10-365 rendered panel facts: one current route per nav surface, the version tile,
    // closed empty/card vocabularies, real attention actions and the four-label phone app bar.
    opsSemantics: { pageTokens: 1, routeNavCurrents: [1], viewNavCurrents: 0, appBarCurrents: 0, versionSites: 0,
      versionInOverviewTile: false, versionDuplicatedInMachine: false, emptyKeys: [], cardKinds: [], artifacts: 0,
      appBarLabels: [], attentionActions: ['Open console', 'Check now'], statusStrip: 1, actionHeading: true },
    skip: { exists: true, first: true, targetExists: true, targetMain: true, targetFocusable: true },
    controls: [], texts: [text()], panes: [], boxes: [], motions: [], focus: null,
  };
}
const check = (input, options) => {
  assert.equal(typeof audit.checkDeviceUiSnapshot, 'function', 'checker export must exist');
  return audit.checkDeviceUiSnapshot(input, options);
};
const has = (result, name) => result.failures.some(f => f.check === name);

test('fails closed on missing, malformed, truncated and nonfinite snapshot facts', () => {
  for (const bad of [null, {}, [], { ...snapshot(), texts: undefined }, { ...snapshot(), controls: [null] }, { ...snapshot(), viewport: { width: NaN, height: 900, scale: 1 } }, { ...snapshot(), captureError: 'failed' }]) {
    assert.equal(has(check(bad), 'snapshot'), true);
  }
});

test('allows no-goal states by default but enforces explicit heading expectations', () => {
  assert.deepEqual(check(snapshot()).failures, []);
  assert.equal(has(check(snapshot(), { expectedH1Count: 1 }), 'headings'), true);
  const s = snapshot(); s.headings = [{ selector: 'h1:nth-of-type(1)', level: 1 }, { selector: 'h1:nth-of-type(2)', level: 1 }];
  assert.equal(has(check(s), 'headings'), true);
});

test('computes WCAG sRGB luminance instead of averaging channels', () => {
  const s = snapshot(); s.texts = [text('rgb(255, 0, 0)')];
  const result = check(s);
  assert.equal(has(result, 'text-contrast'), true);
  assert.ok(Math.abs(result.metrics.minTextContrast - 3.99847677) < 0.000001);
});

test('composites translucent foregrounds and nested background/group opacity', () => {
  const s = snapshot(); s.texts = [text('rgba(0, 0, 0, 0.5)')];
  assert.ok(Math.abs(check(s).metrics.minTextContrast - 3.97665302) < 0.000001);
  s.texts = [text('rgb(0 0 0)', [layer('rgb(255 255 255)'), layer('rgba(255, 255, 255, 0.5)', 0.5)])];
  assert.ok(Math.abs(check(s).metrics.minTextContrast - 3.97665302) < 0.000001);
  s.texts = [text('color(srgb 0 0 0 / 100%)', [layer('color(srgb 1 1 1)')])];
  assert.equal(check(s).metrics.minTextContrast, 21);
});

test('uses unrounded 4.5 contrast threshold and distinct 3 focus threshold', () => {
  const s = snapshot(); s.texts = [text('rgb(118 118 118)')];
  assert.equal(has(check(s), 'text-contrast'), false);
  s.texts = [text('rgb(119 119 119)')];
  assert.equal(has(check(s), 'text-contrast'), true);
  s.texts = [text()];
  s.focus = { selector: 'button:nth-of-type(1)', visible: true, focusVisible: true, outlineStyle: 'solid', outlineWidth: 2, outlineOffset: 2, color: 'rgb(148 148 148)', layers: [layer()] };
  assert.equal(has(check(s, { checkFocus: true }), 'focus-contrast'), false);
  s.focus.color = 'rgb(149 149 149)';
  assert.equal(has(check(s, { checkFocus: true }), 'focus-contrast'), true);
});

test('rejects unknown color formats, alpha ranges, and image backgrounds instead of claiming contrast', () => {
  for (const color of ['lab(50 0 0)', 'rgba(0,0,0,2)', 'rgb(999 0 0)', 'secret-value']) {
    const s = snapshot(); s.texts = [text(color)];
    assert.equal(has(check(s), 'text-contrast-unmeasured'), true);
    assert.equal(JSON.stringify(check(s)).includes(color), false);
  }
  const s = snapshot(); s.texts[0].layers[0].backgroundImage = 'linear-gradient(white, black)';
  assert.equal(has(check(s), 'text-contrast-unmeasured'), true);
});

test('checks font and control boundaries and exempts bounded intentional scroll only', () => {
  const s = snapshot(); s.texts[0].fontSize = 12.99;
  assert.equal(has(check(s), 'key-text-size'), true);
  s.texts[0].category = 'meta'; s.texts[0].fontSize = 12;
  assert.equal(has(check(s), 'meta-text-size'), false);
  s.controls = [{ selector: 'button:nth-of-type(1)', kind: 'button', height: 31.9, named: true, visibleLabel: true, keyboard: true, ariaHidden: false, disabled: false }];
  assert.equal(has(check(s), 'control-size'), true);
  s.controls[0].height = 32;
  assert.equal(has(check(s), 'control-size'), false);
  s.panes = [{ selector: 'pre:nth-of-type(1)', clientWidth: 200, scrollWidth: 500, intentional: true, left: 16, right: 216, containerLeft: 16, containerRight: 374 }];
  assert.equal(has(check(s), 'pane-overflow'), false);
  s.panes[0].containerRight = 500;
  assert.equal(has(check(s), 'pane-overflow'), true);
  s.panes[0].containerRight = 374; s.panes[0].intentional = false;
  assert.equal(has(check(s), 'pane-overflow'), true);
});

test('checks labels, landmarks, skip, nav and positive tabindex without leaking supplied diagnostics', () => {
  const s = snapshot(); s.controls = [{ selector: 'secret-value', kind: 'input', height: 32, named: false, visibleLabel: false, keyboard: false, ariaHidden: true, disabled: false }];
  s.landmarks = []; s.skip.first = false; s.nav[0].links[1].current = true;
  const result = check(s);
  for (const name of ['control-name', 'input-label', 'keyboard', 'hidden-focus', 'main-landmark', 'skip-link', 'navigation']) assert.equal(has(result, name), true, name);
  assert.equal(JSON.stringify(result).includes('secret-value'), false);

  // R10-365: the same checker scores the restored Overview IA, with stricter assertions.
  assert.deepEqual(check(snapshot(), { opsParity: true }).failures, [], 'the parity fixture is clean');
  const parityCases = [
    ['pageTokens', 3, 'ops-current-route'],
    ['pageTokens', 0, 'ops-current-route'],
    ['viewNavCurrents', 1, 'ops-view-current'],
    ['versionSites', 2, 'ops-version-once'],
    ['statusStrip', 0, 'ops-status-strip'],
    ['attentionActions', [], 'ops-status-strip'],
  ];
  for (const [key, value, failure] of parityCases) {
    const bad = snapshot(); bad.opsSemantics[key] = value;
    assert.equal(has(check(bad, { opsParity: true }), failure), true, `${key} must be verified`);
  }
  const versionOutsideTile = snapshot();
  versionOutsideTile.opsSemantics.versionSites = 1;
  versionOutsideTile.opsSemantics.versionInOverviewTile = false;
  assert.equal(has(check(versionOutsideTile, { opsParity: true }), 'ops-version-once'), true,
    'a version outside the Overview tile must fail');
  const versionInMachine = snapshot();
  versionInMachine.opsSemantics.versionDuplicatedInMachine = true;
  assert.equal(has(check(versionInMachine, { opsParity: true }), 'ops-version-once'), true,
    'a second version copy in Machine details must fail');
  const tooManyActions = snapshot();
  tooManyActions.opsSemantics.attentionActions = ['a', 'b', 'c'];
  assert.equal(has(check(tooManyActions, { opsParity: true }), 'ops-status-strip'), true,
    'more than two attention actions must fail');
  for (const [key, value, failure] of [
    ['emptyKeys', ['E8'], 'ops-empty-key'],
    ['cardKinds', ['agent_step', 'unknown'], 'ops-typed-card'],
    ['appBarLabels', ['Overview', 'Activity', 'Terminal', 'Machine', 'Fleet'], 'ops-app-bar'],
    ['routeNavCurrents', [2], 'ops-current-route'],
  ]) {
    const bad = snapshot(); bad.opsSemantics[key] = value;
    assert.equal(has(check(bad), failure), true, `${key} must be verified`);
  }
  const missing = snapshot(); delete missing.opsSemantics;
  assert.equal(has(check(missing, { opsParity: true }), 'ops-semantics-snapshot'), true,
    'a caller asking for parity must supply its rendered facts');
});

test('the legacy two-route activity carve-out stays locked to that fixture shape', () => {
  const badOps = { versionSites: 3, emptyKeys: ['E8'], cardKinds: ['unknown'],
    statusStrip: 0, actionHeading: false, attentionActions: [] };
  const legacy = snapshot();
  legacy.opsSemantics = { ...legacy.opsSemantics, ...badOps };
  const carved = check(legacy, { expectedRoute: '/activity', opsParity: true });
  for (const name of ['ops-version-once', 'ops-empty-key', 'ops-typed-card', 'ops-status-strip']) {
    assert.equal(has(carved, name), false, `${name} is skipped only for the legacy fixture`);
  }
  assert.equal(has(carved, 'navigation'), false, 'the two-route contract itself stays strict');
  assert.equal(has(carved, 'ops-current-route'), false, 'current-route parity is still enforced');

  // The same /activity route on the product renderer is NOT a legacy fixture: every ops check applies.
  const product = snapshot();
  product.nav = [{ selector: 'nav:nth-of-type(1)', kind: 'desktop', named: true, links: [
    { path: '/panel', current: false, named: true, keyboard: true, visible: true },
    { path: '/activity', current: true, named: true, keyboard: true, visible: true },
    { path: '/panel', current: false, named: true, keyboard: true, visible: true },
    { path: '/panel', current: false, named: true, keyboard: true, visible: true },
  ] }];
  product.opsSemantics = { ...product.opsSemantics, ...badOps };
  const applied = check(product, { expectedRoute: '/activity', opsParity: true });
  for (const name of ['ops-version-once', 'ops-empty-key', 'ops-typed-card', 'ops-status-strip']) {
    assert.equal(has(applied, name), true, `${name} must apply to the product renderer`);
  }

  // Two links alone are not enough: the carve-out also needs the /activity route expectation.
  const notCarved = check(legacy, { expectedRoute: '/panel' });
  assert.equal(has(notCarved, 'ops-empty-key'), true, 'the carve-out requires expectedRoute /activity');
});

test('the visible phone app bar owns exactly one current-page marker', () => {
  const phone = snapshot();
  phone.opsSemantics.appBarLabels = ['Overview', 'Activity', 'Terminal', 'Machine'];
  phone.opsSemantics.appBarCurrents = 1;
  phone.opsSemantics.routeNavCurrents = []; // the closed disclosure and rail are not rendered
  assert.deepEqual(check(phone).failures, [], 'one current on the rendered app bar is clean');
  const missing = structuredClone(phone); missing.opsSemantics.appBarCurrents = 0;
  assert.equal(has(check(missing), 'ops-app-bar-current'), true, 'the rendered bar must carry the marker');
  const many = structuredClone(phone); many.opsSemantics.appBarCurrents = 2;
  assert.equal(has(check(many), 'ops-app-bar-current'), true, 'the bar may not carry two markers');
  const desktop = snapshot(); desktop.opsSemantics.appBarCurrents = 1;
  assert.equal(has(check(desktop), 'ops-app-bar-current'), true, 'a hidden bar must carry none');
});

test('a closed phone menu may not claim the current marker while the app bar owns it', () => {
  const s = closedMenuSnapshot();
  s.opsSemantics.appBarLabels = ['Overview', 'Activity', 'Terminal', 'Machine'];
  s.opsSemantics.appBarCurrents = 1;
  s.opsSemantics.routeNavCurrents = [];
  const links = s.navigationMenus[0].ownedNavigation.links;
  for (const link of links) link.current = false;
  assert.equal(has(check(s, { expectedRoute: '/activity' }), 'navigation'), false,
    'the visible app bar is the one current route');
  links[1].current = true;
  assert.equal(has(check(s, { expectedRoute: '/activity' }), 'navigation'), true,
    'a closed menu must not steal the single visible current marker');

  // Opening the menu keeps the marker on the app bar; the menu still owns both real routes.
  for (const link of links) { link.current = false; link.visible = true; }
  s.navigationMenus[0].open = true;
  s.nav = [{ selector: 'details:nth-of-type(1)>nav:nth-of-type(1)', kind: 'mobile', named: true, links }];
  assert.equal(has(check(s, { expectedRoute: '/activity' }), 'navigation'), false,
    'an open menu exposes real routes without a second current marker');
});

test('detects text clipping from raw rectangles while allowing reachable vertical page content', () => {
  const s = snapshot();
  const box = { selector: 'p:nth-of-type(1)', left: 16, right: 374, limitLeft: 0, limitRight: 390, top: 2000, bottom: 2020, limitTop: null, limitBottom: null, intentional: false, containerLeft: 16, containerRight: 374 };
  s.boxes = [box];
  assert.equal(has(check(s), 'clipping'), false);
  box.right = 400;
  assert.equal(has(check(s), 'clipping'), true);
  box.right = 374; box.limitBottom = 2010;
  assert.equal(has(check(s), 'clipping'), true);
});

test('requires real emulation facts and visible solid keyboard focus when requested', () => {
  const s = snapshot();
  for (const [options, failure] of [[{ viewportWidth: 1280 }, 'viewport'], [{ forcedColors: true }, 'forced-colors'], [{ reducedMotion: true }, 'reduced-motion'], [{ zoom: 2 }, 'zoom'], [{ checkFocus: true }, 'focus']]) assert.equal(has(check(s, options), failure), true);
  s.media.reducedMotion = true;
  s.motions = [{ selector: 'button:nth-of-type(1)', transitionDurations: [0.12], animationDurations: [0], scrollBehavior: 'auto' }];
  assert.equal(has(check(s, { reducedMotion: true }), 'motion'), true);
});

test('rejects invalid options instead of weakening checks', () => {
  for (const options of [null, { expectedH1Count: -1 }, { viewportWidth: Infinity }, { checkFocus: 'yes' }, { zoom: 0 }]) assert.equal(has(check(snapshot(), options), 'options'), true);
});

// ---- A11y gate extension: xterm ANSI contrast, disabled text, card radius, hit areas ----
// Raw checker inputs. These are fixtures, never a DOM substitute or a rendered-page claim.
const extLayer = backgroundColor => ({ backgroundColor, backgroundImage: 'none', opacity: 1 });
const cardCorners = (value = '20px') => ({ topLeft: value, topRight: value, bottomLeft: value, bottomRight: value });
function extensionFixture() {
  const lightAnsi = {
    black: '#1d1d1f', red: '#a52a22', green: '#146c34', yellow: '#7a4b00',
    blue: '#1d4ed8', magenta: '#7e22ce', cyan: '#0e7490', white: '#4a4a4f',
    brightBlack: '#737378', brightRed: '#a52a22', brightGreen: '#146c34', brightYellow: '#7a4b00',
    brightBlue: '#1d4ed8', brightMagenta: '#7e22ce', brightCyan: '#0e7490', brightWhite: '#1d1d1f',
  };
  const darkAnsi = {
    black: '#98989d', red: '#ff7b72', green: '#7ee787', yellow: '#f2cc60',
    blue: '#6cb6ff', magenta: '#c084fc', cyan: '#22d3ee', white: '#d4d4d4',
    brightBlack: '#a1a1a6', brightRed: '#ff7b72', brightGreen: '#7ee787', brightYellow: '#f2cc60',
    brightBlue: '#6cb6ff', brightMagenta: '#c084fc', brightCyan: '#22d3ee', brightWhite: '#f5f5f7',
  };
  const one = (scheme, ansi, fg, bg) => ({
    schemaVersion: 1, scheme,
    terminal: { canvas: scheme === 'light' ? '#ffffff' : '#1e1f22', ansi },
    disabledText: [{ selector: 'button:nth-of-type(1)', color: fg, layers: [extLayer(bg)] }],
    cardRadii: [{ key: 'card:0', selector: 'div:nth-of-type(1)', radius: cardCorners() }],
    hitAreas: [{ selector: 'button:nth-of-type(1)', width: 80, height: 34, hitTested: true, hittable: true }],
  });
  return { light: one('light', lightAnsi, '#737378', '#ffffff'), dark: one('dark', darkAnsi, '#aaaab0', '#3a3a3c') };
}
const EXT_CHECKS = ['checkTerminalAnsiContrast', 'checkDisabledTextContrast', 'checkCardRadiusParity', 'checkHitAreas'];

test('a11y extension accepts a well-formed light/dark fixture and reports metrics', () => {
  for (const name of EXT_CHECKS) assert.equal(typeof audit[name], 'function', `${name} export must exist`);
  assert.equal(typeof audit.checkA11yExtension, 'function', 'aggregate export must exist');
  const pair = extensionFixture();
  for (const name of EXT_CHECKS) assert.deepEqual(audit[name](pair).failures, [], name);
  const all = audit.checkA11yExtension(pair);
  assert.deepEqual(all.failures, []);
  assert.ok(all.metrics.minAnsiContrast >= 4.5);
  assert.ok(all.metrics.minDisabledTextContrast >= 4.5);
  assert.equal(all.metrics.cardRadiusCount, 1);
  assert.equal(all.metrics.minHitDimension, 34);
  assert.equal(pair.light.cardRadii[0].key, 'card:0');
  assert.deepEqual(Object.keys(pair.light.cardRadii[0].radius), ['topLeft', 'topRight', 'bottomLeft', 'bottomRight']);
  assert.equal(pair.light.hitAreas[0].hitTested, true);
  assert.equal(pair.light.hitAreas[0].hittable, true);
  // A dark light-scheme canvas passes against the fixed defaults but fails against the
  // canvas actually rendered, both through the direct check and through the snapshot merger.
  const darkCanvas = extensionFixture();
  darkCanvas.light.terminal.canvas = '#1e1f22';
  assert.equal(has(audit.checkTerminalAnsiContrast(darkCanvas), 'terminal-ansi-contrast'), false);
  const derived = { lightBackground: darkCanvas.light.terminal.canvas, darkBackground: darkCanvas.dark.terminal.canvas };
  assert.equal(has(audit.checkTerminalAnsiContrast(darkCanvas, derived), 'terminal-ansi-contrast'), true);
  const merged = check({ ...snapshot(), a11yExtension: darkCanvas });
  assert.equal(has(merged, 'terminal-ansi-contrast'), true, 'device snapshot must score ANSI on the captured canvas');
  assert.ok(merged.metrics.a11yExtension, 'device snapshot must report extension metrics');
});

test('terminal ANSI check fails on unreadable colors in either scheme and on missing paint', () => {
  const light = extensionFixture(); light.light.terminal.ansi.red = '#ffff00';
  assert.equal(has(audit.checkTerminalAnsiContrast(light), 'terminal-ansi-contrast'), true);
  const dark = extensionFixture(); dark.dark.terminal.ansi.brightBlue = '#1d1d1f';
  assert.equal(has(audit.checkTerminalAnsiContrast(dark), 'terminal-ansi-contrast'), true);
  const missing = extensionFixture(); delete missing.light.terminal.ansi.green;
  assert.equal(has(audit.checkTerminalAnsiContrast(missing), 'terminal-ansi-paint'), true);
  const bad = extensionFixture(); bad.dark.terminal.ansi.cyan = 'secret-value';
  assert.equal(has(audit.checkTerminalAnsiContrast(bad), 'terminal-ansi-paint'), true);
  assert.equal(JSON.stringify(audit.checkTerminalAnsiContrast(bad)).includes('secret-value'), false);
});

test('disabled text check fails below 4.5 and on unsupported paint without echoing diagnostics', () => {
  const low = extensionFixture(); low.dark.disabledText[0].color = '#3a3a3c';
  assert.equal(has(audit.checkDisabledTextContrast(low), 'disabled-text-contrast'), true);
  const unmeasured = extensionFixture(); unmeasured.light.disabledText[0].color = 'secret-value';
  const result = audit.checkDisabledTextContrast(unmeasured);
  assert.equal(has(result, 'disabled-text-contrast-unmeasured'), true);
  assert.equal(JSON.stringify(result).includes('secret-value'), false);
  const absent = extensionFixture(); absent.dark.disabledText = [];
  assert.deepEqual(audit.checkDisabledTextContrast(absent).failures, [], 'absent disabled text stays vacuous by default');
  assert.equal(has(audit.checkDisabledTextContrast(absent, { minDisabledTextSamples: 1 }), 'disabled-text-evidence'), true);
  assert.equal(has(audit.checkDisabledTextContrast(extensionFixture(), { minDisabledTextSamples: 1 }), 'disabled-text-evidence'), false);
});

test('card radius parity fails when schemes disagree or one scheme has no evidence', () => {
  const mismatch = extensionFixture(); mismatch.dark.cardRadii[0].radius.topRight = '12px';
  assert.equal(has(audit.checkCardRadiusParity(mismatch), 'card-radius-parity'), true);
  const absent = extensionFixture(); absent.light.cardRadii = [];
  assert.equal(has(audit.checkCardRadiusParity(absent), 'card-radius-evidence'), true);
  const renumbered = extensionFixture();
  renumbered.light.cardRadii[0].selector = 'div:nth-of-type(2)';
  renumbered.dark.cardRadii[0].selector = 'div:nth-of-type(3)';
  assert.deepEqual(audit.checkCardRadiusParity(renumbered).failures, [], 'stable keys ignore scheme-dependent selector renumbering');
  const missingKey = extensionFixture(); missingKey.dark.cardRadii[0].key = 'card:1';
  assert.equal(has(audit.checkCardRadiusParity(missingKey), 'card-radius-parity'), true);
});

test('hit area check fails below 32px in either dimension', () => {
  const short = extensionFixture(); short.dark.hitAreas[0].height = 20;
  assert.equal(has(audit.checkHitAreas(short), 'hit-area'), true);
  const narrow = extensionFixture(); narrow.light.hitAreas[0].width = 31;
  assert.equal(has(audit.checkHitAreas(narrow), 'hit-area'), true);
  const absent = extensionFixture(); absent.dark.hitAreas = [];
  assert.equal(has(audit.checkHitAreas(absent), 'hit-area-evidence'), true);
  const occluded = extensionFixture(); occluded.light.hitAreas[0].hittable = false;
  assert.equal(has(audit.checkHitAreas(occluded), 'hit-area-occluded'), true);
  assert.equal(has(audit.checkHitAreas(extensionFixture()), 'hit-area-occluded'), false);
});

test('extension checks fail closed on malformed evidence and invalid options', () => {
  const good = extensionFixture();
  const bad = [null, {}, { light: null }, { ...good, dark: { ...good.dark, captureError: 'failed' } },
    { ...good, light: { ...good.light, terminal: { canvas: '#fff', ansi: [] } } },
    { ...good, light: { ...good.light, cardRadii: [{ selector: 'div:nth-of-type(1)', radius: cardCorners() }] } },
    { ...good, dark: { ...good.dark, cardRadii: [{ key: 'card:0', selector: 'div:nth-of-type(1)', radius: { topLeft: '20px' } }] } },
    { ...good, light: { ...good.light, hitAreas: [{ selector: 'button:nth-of-type(1)', width: 80, height: 34 }] } }];
  for (const name of EXT_CHECKS) for (const input of bad) {
    assert.equal(has(audit[name](input), 'a11y-extension-snapshot'), true, name);
  }
  for (const options of [null, { minContrast: 0 }, { minContrast: Infinity }, { minHit: null }, { lightBackground: 'secret-value' },
    { minDisabledTextSamples: -1 }, { minDisabledTextSamples: 1.5 }]) {
    assert.equal(has(audit.checkA11yExtension(good, options), 'options'), true);
  }
});

test('extension capture serializes into Chromium and reads computed theme facts', async () => {
  const snap = await captureInChrome(
    '<style>:root{--term-red:#a52a22;--term-bg:#fff}</style><button disabled>Close</button><button aria-disabled="true">Later</button><div class="card">Card</div>',
    { expression: `(${audit.captureA11yExtensionSnapshot.toString()})()` });
  assert.equal(snap.schemaVersion, 1);
  assert.equal(snap.scheme, 'light');
  assert.equal(snap.terminal.canvas, '#fff');
  assert.equal(snap.terminal.ansi.red, '#a52a22');
  assert.equal(snap.disabledText.length, 2, 'both :disabled and [aria-disabled="true"] must be sampled');
  assert.equal(snap.cardRadii.length, 1);
  assert.equal(snap.cardRadii[0].key, 'card:0');
  assert.deepEqual(Object.keys(snap.cardRadii[0].radius).sort(), ['bottomLeft', 'bottomRight', 'topLeft', 'topRight']);
  assert.equal(snap.hitAreas.length, 2);
  assert.ok(snap.hitAreas.every(area => area.hitTested && area.hittable), 'hit boxes must carry a real elementFromPoint result');
});

// Below-fold hit testing: the rendered panel's own scroller is taller than the viewport, so a
// painted, reachable control can sit past the fold. The gate must scroll it into view, hit-test
// the control there, and leave the document scroll exactly as it found it. These fixtures use the
// real serialized capture in Chromium, never a hand-built snapshot.
const foldCapture = (markup, selector = '.below') => captureInChrome(markup, {
  expression: `(() => {
    const scroller = document.querySelector('.scroller');
    const before = scroller.scrollTop;
    const snap = (${audit.captureA11yExtensionSnapshot.toString()})();
    const afterSnap = scroller.scrollTop;
    const live = (${audit.hitTestLiveControl.toString()})({ selector: ${JSON.stringify(selector)} });
    return { snap, live, before, afterSnap, after: scroller.scrollTop };
  })()`,
});

test('a below-fold control passes after the gate scrolls it into view and restores scroll', async t => {
  const capture = await foldCapture('<style>.scroller{height:120px;overflow-y:auto;border:1px solid #000}.spacer{height:900px}.below{display:inline-block;width:80px;height:40px;background:#fff;border:1px solid #000}</style><div class="scroller"><div class="spacer"></div><button class="below">Open Terminal</button></div>');
  assert.equal(capture.snap.captureError, undefined, 'the real capture must finish');
  assert.equal(capture.snap.hitAreas.length, 1, 'the reachable control is the only painted hit target');
  const [area] = capture.snap.hitAreas;
  assert.equal(area.hitTested, true);
  assert.deepEqual({ width: area.width, height: area.height }, { width: 80, height: 40 });
  assert.equal(area.hittable, true, 'a painted control past the fold is hit-tested at its scrolled centre');
  assert.equal(capture.afterSnap, capture.before, 'serialized capture must restore the scroller offset');
  assert.equal(capture.after, capture.before, 'live DOM hit test must restore the scroller offset too');
  assert.equal(capture.live.count, 1);
  assert.equal(capture.live.hitTested, true);
  assert.equal(capture.live.hittable, true, 'the rendered gate live hit test also scrolls past the fold');
  assert.deepEqual(audit.checkHitAreas({ light: capture.snap, dark: { ...capture.snap, scheme: 'dark' } }).failures, [],
    'a scrolled-to control must not produce an occlusion failure');
  t.diagnostic(JSON.stringify({ scrollerHeight: 120, spacerHeight: 900, scrollBefore: capture.before, scrollAfter: capture.after, area }));
});

test('a fixed element that covers a control still fails, in view and past the fold', async t => {
  const blocker = '<div class="blocker" style="position:fixed;left:0;top:0;width:100%;height:100%;z-index:99;background:rgba(0,0,0,.3)"></div>';
  const observations = [];
  for (const [name, markup] of [
    ['in-view', `<style>.below{display:inline-block;width:80px;height:40px;background:#fff}</style><button class="below">Covered</button>${blocker}`],
    ['below-fold', `<style>.scroller{height:120px;overflow-y:auto;border:1px solid #000}.spacer{height:900px}.below{display:inline-block;width:80px;height:40px;background:#fff}</style><div class="scroller"><div class="spacer"></div><button class="below">Covered</button></div>${blocker}`],
  ]) {
    const capture = name === 'below-fold' ? await foldCapture(markup) : await captureInChrome(markup, {
      expression: `(() => {
        const snap = (${audit.captureA11yExtensionSnapshot.toString()})();
        const live = (${audit.hitTestLiveControl.toString()})({ selector: '.below' });
        return { snap, live };
      })()`,
    });
    assert.equal(capture.snap.hitAreas.length, 1, `${name} control is still painted evidence`);
    const area = capture.snap.hitAreas[0];
    assert.equal(area.hitTested, true, `${name} control is still hit-tested`);
    assert.equal(area.hittable, false, `${name} control covered by a fixed element must stay a failure`);
    const pair = { light: capture.snap, dark: { ...capture.snap, scheme: 'dark' } };
    assert.equal(has(audit.checkHitAreas(pair), 'hit-area-occluded'), true,
      `${name} real occlusion must still fail the gate`);
    assert.equal(capture.live.hitTested, true, `${name} live CTA hit test still measures the control`);
    assert.equal(capture.live.hittable, false, `${name} real occlusion must fail the live hit test too`);
    observations.push({ name, hittable: area.hittable, liveHittable: capture.live.hittable });
  }
  t.diagnostic(JSON.stringify(observations));
});

test('hidden, transparent and closed-menu content stays out of hit-area evidence', async t => {
  const result = await captureInChrome('<style>.scroller{height:120px;overflow-y:auto;border:1px solid #000}.spacer{height:900px}.below{display:inline-block;width:80px;height:40px}</style><div class="scroller"><div class="spacer"></div><button class="below">Open Terminal</button><button style="display:none">Gone</button><button style="visibility:hidden">Invisible</button><button style="opacity:0">Faded</button></div><details><summary>Menu</summary><nav style="display:none"><a href="/panel">This machine</a></nav></details>', {
    expression: `(() => {
      const snap = (${audit.captureA11yExtensionSnapshot.toString()})();
      const all = [...document.querySelectorAll('button,a[href],summary')];
      const painted = all.filter(el => {
        const cs = getComputedStyle(el), r = el.getBoundingClientRect();
        return cs.display !== 'none' && cs.visibility !== 'hidden' && Number(cs.opacity) > 0
          && el.getClientRects().length > 0 && r.width > 0 && r.height > 0;
      }).length;
      return { snap, total: all.length, painted };
    })()`,
  });
  assert.equal(result.snap.captureError, undefined);
  assert.equal(result.total, 6, 'six controls exist in the fixture DOM');
  assert.equal(result.painted, 2, 'only the reachable button and the summary are painted');
  assert.equal(result.snap.hitAreas.length, 2, 'capture excludes hidden and closed controls');
  assert.ok(result.snap.hitAreas.every(area => area.hitTested && area.hittable),
    'the two painted controls are both reachable after measurement');
  t.diagnostic(JSON.stringify({ total: result.total, painted: result.painted, measured: result.snap.hitAreas.length }));
});

test('the CDP target witness retries a late endpoint and accepts only a usable page target', async () => {
  let lists = 0;
  const server = createServer((request, response) => {
    response.setHeader('content-type', 'application/json');
    if (request.url === '/json/version') { response.end('{"Browser":"Chromium"}'); return; }
    lists += 1;
    // The endpoint answers before the page is usable: an empty list first, then a page with no
    // transport, and only then the page target the capture can attach to.
    if (lists === 1) response.end('[]');
    else if (lists === 2) response.end(JSON.stringify([{ type: 'page' }]));
    else response.end(JSON.stringify([{ type: 'page', webSocketDebuggerUrl: 'ws://127.0.0.1/devtools/page/1' }]));
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  try {
    const result = await waitForPageTarget({ port: server.address().port, deadlineMs: 5000, sleep: () => delay(5) });
    assert.equal(result.attempts, 3, 'two unusable answers were retried, not accepted');
    assert.equal(result.target.webSocketDebuggerUrl, 'ws://127.0.0.1/devtools/page/1');
    assert.ok(result.elapsedMs < 5000);
  } finally {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
});

test('the CDP target witness fails with a named bounded reason instead of a bare timeout', async () => {
  // A fake clock keeps the assertion about the bounded retry independent of host load: each
  // failed attempt advances time by its backoff, so the deadline is exhausted deterministically.
  let clock = 0;
  const error = await waitForPageTarget({
    port: 43210,
    deadlineMs: 600,
    requestTimeoutMs: 100,
    now: () => clock,
    sleep: async ms => { clock += ms; },
    fetchImpl: async () => { throw Object.assign(new TypeError('fetch failed'), { cause: { code: 'ECONNREFUSED' } }); },
  }).then(() => null, failure => failure);
  assert.equal(error.code, 'CDP_TARGET_UNAVAILABLE');
  assert.match(error.message, /^CDP_TARGET_UNAVAILABLE attempts=\d+ elapsed_ms=\d+ port=43210 last=TypeError: fetch failed \(ECONNREFUSED\)$/);
  assert.equal(error.diagnostics.attempts, 2, 'the witness retried once before the deadline');
  assert.equal(error.diagnostics.elapsedMs, 750, 'elapsed time is the observed retry budget');
});

test('the CDP target witness stops at once when the browser is gone', async () => {
  let clock = 0;
  const error = await waitForPageTarget({
    port: 43210,
    deadlineMs: 30000,
    now: () => clock,
    sleep: async ms => { clock += ms; },
    fetchImpl: async () => { throw new TypeError('fetch failed'); },
    abort: () => 'Chromium exited with code 1',
  }).then(() => null, failure => failure);
  assert.match(error.message, /last=Chromium exited with code 1$/);
  assert.equal(error.diagnostics.elapsedMs, 0, 'a dead browser does not burn the 30 s budget');
});
