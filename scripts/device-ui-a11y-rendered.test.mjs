// Rendered a11y gate: score the four headline checks on the panel Chromium actually painted.
//
// This is the committed form of the one-off /tmp baseline. It serves the output of
// `render_panel_for_review` read-only (SUMMRISE_A11Y_PANEL_DIR; /panel/<asset> resolves under
// device/device/assets), emulates light and dark over CDP, and serializes the real
// captureA11yExtensionSnapshot into the page at 390 and 1280. No synthetic fixture stands in for
// the panel and there is no skip: a missing render, missing Chrome or failed capture is a failure.
//
// Run: CHROME=/path/to/chrome SUMMRISE_A11Y_PANEL_DIR=/path/to/panel-pages \
//      node --test scripts/device-ui-a11y-rendered.test.mjs
import test, { before, after } from 'node:test';
import assert from 'node:assert/strict';
import * as audit from './device-ui-a11y.mjs';
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { existsSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, extname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';

const PANEL_DIR = process.env.SUMMRISE_A11Y_PANEL_DIR;
const PANEL_FILE = 'panel.html';
const ASSETS = resolve(dirname(fileURLToPath(import.meta.url)), '../device/device/assets');
const WIDTHS = [390, 1280];
const SCHEMES = ['light', 'dark'];
const ANSI_ROLES = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white',
  'brightBlack', 'brightRed', 'brightGreen', 'brightYellow', 'brightBlue', 'brightMagenta', 'brightCyan', 'brightWhite'];
const ROOT = PANEL_DIR ? resolve(PANEL_DIR) : '';

if (!PANEL_DIR || !existsSync(join(ROOT, PANEL_FILE))) {
  throw new Error('SUMMRISE_A11Y_PANEL_DIR must contain panel.html from render_panel_for_review');
}
// An explicit, existing CHROME pin is authoritative: spawning `--version` on a loaded runner can
// itself time out, and a pinned path must not turn that flake into a false "no browser" result.
const chrome = process.env.CHROME && existsSync(process.env.CHROME) ? process.env.CHROME
  : [process.env.CHROME, 'google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser']
    .find(command => command && spawnSync(command, ['--version'], { encoding: 'utf8', timeout: 5000 }).status === 0);
if (!chrome) throw new Error('Chromium is required for the rendered a11y gate (set CHROME)');

const state = { width: {}, socket: null, browser: null, server: null, url: '' };
const MIME = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png' };

function readOnlyServer() {
  return createServer((request, response) => {
    const path = decodeURIComponent(new URL(request.url, 'http://127.0.0.1').pathname);
    let file, root;
    if (path.startsWith('/panel/')) {
      file = resolve(ASSETS, path.slice('/panel/'.length)); root = ASSETS;
    } else {
      file = resolve(ROOT, path === '/' ? PANEL_FILE : path.slice(1)); root = ROOT;
    }
    if (!file.startsWith(root + sep) || (file !== resolve(ROOT, PANEL_FILE) && extname(file) !== '.html'
      && !path.startsWith('/panel/'))) {
      response.writeHead(404); response.end(); return;
    }
    try {
      const body = readFileSync(file);
      response.writeHead(200, { 'content-type': MIME[extname(file)] || 'application/octet-stream',
        'content-length': body.length, 'cache-control': 'no-store' });
      response.end(body);
    } catch { response.writeHead(404); response.end(); }
  });
}

before(async () => {
  const server = readOnlyServer();
  await new Promise((ok, fail) => { server.once('error', fail); server.listen(0, '127.0.0.1', ok); });
  state.server = server;
  state.url = `http://127.0.0.1:${server.address().port}/${PANEL_FILE}`;

  // A loaded runner can delay the first Chrome launch well past its own port deadline. Retry the
  // whole launch a bounded number of times, with a diagnostic that says whether Chrome exited or
  // merely failed to publish; never turn that into a green run.
  let browser, port;
  for (let attempt = 1; attempt <= 3; attempt++) {
    const profile = mkdtempSync(join(tmpdir(), 'a11y-rendered-'));
    browser = spawn(chrome, ['--headless=new', '--no-sandbox', '--disable-gpu', '--no-zygote',
      '--disable-dev-shm-usage', '--disable-background-networking', '--disable-component-update',
      '--no-first-run', '--no-default-browser-check', '--remote-debugging-address=127.0.0.1',
      '--remote-debugging-port=0', `--user-data-dir=${profile}`, 'about:blank'],
    { stdio: 'ignore', detached: true });
    state.browser = browser;
    const portFile = join(profile, 'DevToolsActivePort');
    const portDeadline = Date.now() + 60000;
    for (let i = 0; Date.now() < portDeadline && !existsSync(portFile) && browser.exitCode === null; i++) {
      await delay(Math.min(50 * (1 + Math.floor(i / 20)), 500));
    }
    if (existsSync(portFile)) { port = Number(readFileSync(portFile, 'utf8').split('\n')[0]); break; }
    const detail = browser.exitCode === null ? 'did not publish its debugging port within 60s'
      : `exited before publishing its debugging port (code ${browser.exitCode})`;
    try { process.kill(-browser.pid, 'SIGTERM'); } catch { /* gone */ }
    if (attempt === 3) throw new Error(`Chromium ${detail} after 3 launches`);
    await delay(1000);
  }

  let targets = [], listError = null;
  const listDeadline = Date.now() + 30000;
  for (let i = 0; Date.now() < listDeadline; i++) {
    try {
      const listed = await (await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(5000) })).json();
      targets = Array.isArray(listed) ? listed : [];
      if (targets.some(t => t.type === 'page')) { listError = null; break; }
      listError = 'list contained no page target';
    } catch { listError = 'DevTools list fetch failed'; }
    await delay(Math.min(250 * (i + 1), 1000));
  }
  const target = targets.find(t => t.type === 'page');
  assert.ok(target, `Chromium must expose its page target (${listError || 'DevTools list deadline exceeded'})`);

  let socket;
  for (let i = 0; !socket; i++) {
    const candidate = new WebSocket(target.webSocketDebuggerUrl);
    try {
      await new Promise((ok, fail) => {
        const timer = setTimeout(() => fail(new Error('attach timed out')), 10000);
        candidate.onopen = () => { clearTimeout(timer); ok(); };
        candidate.onerror = () => { clearTimeout(timer); fail(new Error('attach socket error')); };
      });
      socket = candidate;
    } catch (error) {
      candidate.close();
      if (i >= 2) throw new Error(`Chromium websocket did not attach after 3 attempts (${error.message})`);
      await delay(250 * (i + 1));
    }
  }
  state.socket = socket;
  let next = 0;
  const pending = new Map();
  socket.onmessage = event => {
    const message = JSON.parse(event.data), request = pending.get(message.id);
    if (!request) return;
    pending.delete(message.id); clearTimeout(request.timer);
    if (message.error) request.fail(new Error(`CDP ${message.method} failed`));
    else request.ok(message.result);
  };
  const send = (method, params = {}) => new Promise((ok, fail) => {
    const id = ++next, timer = setTimeout(() => { pending.delete(id); fail(new Error(`CDP ${method} timed out`)); }, 30000);
    pending.set(id, { ok, fail, timer });
    socket.send(JSON.stringify({ id, method, params }));
  });
  const evaluate = async expression => {
    const answer = await send('Runtime.evaluate', { expression, returnByValue: true });
    assert.equal(answer.exceptionDetails, undefined, 'rendered page evaluation threw');
    return answer.result.value;
  };
  await send('Page.enable');

  for (const width of WIDTHS) {
    // Emulate before navigation so the panel's own JS lays out for this width from first paint.
    await send('Emulation.setDeviceMetricsOverride', { width, height: 778, deviceScaleFactor: 1, mobile: false });
    await send('Page.navigate', { url: state.url });
    let ready = false;
    for (let i = 0; i < 200; i++) {
      if (await evaluate(`location.href === ${JSON.stringify(state.url)} && document.readyState === 'complete'`)) { ready = true; break; }
      await delay(50);
    }
    assert.ok(ready, `rendered panel did not load at ${width}px`);
    await delay(250);

    const pair = {}, computedTokens = {}, cta = {};
    try {
      for (const scheme of SCHEMES) {
        await send('Emulation.setEmulatedMedia', { media: 'screen', features: [{ name: 'prefers-color-scheme', value: scheme }] });
        await delay(200);
        pair[scheme] = await evaluate(`(${audit.captureA11yExtensionSnapshot.toString()})()`);
        // Identify the phone-width CTA by its own link, not by a font-dependent pixel band: the
        // old 115-125px band matched a different ~117.6px control locally (the "Open Live view"
        // CTA itself measured 127.875x32) and matched nothing on the CI runner. Query the live
        // DOM with the same selector/hit-test rules as captureA11yExtensionSnapshot instead.
        cta[scheme] = await evaluate(`(() => {
          const links = [...document.querySelectorAll('a.final-btn[href*="view=live"]')];
          if (links.length !== 1) return { count: links.length };
          const el = links[0], r = el.getBoundingClientRect(), parts = [];
          for (let node = el; node && node.nodeType === 1; node = node.parentElement) {
            const tag = node.localName;
            const siblings = node.parentElement
              ? [...node.parentElement.children].filter(s => s.localName === tag) : [node];
            parts.unshift(tag + ':nth-of-type(' + (siblings.indexOf(node) + 1) + ')');
          }
          const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
          return {
            count: 1, selector: parts.join('>'), width: r.width, height: r.height,
            hitTested: true, hittable: !!top && (top === el || el.contains(top) || top.contains(el)),
          };
        })()`);
        computedTokens[scheme] = await evaluate(`(() => {
          const body = getComputedStyle(document.body), root = getComputedStyle(document.documentElement);
          const token = name => body.getPropertyValue(name).trim() || root.getPropertyValue(name).trim();
          return token('--term-bg') || token('--term-canvas') || token('--surface');
        })()`);
      }
    } finally {
      await send('Emulation.setEmulatedMedia', { features: [] });
    }
    const raw = await evaluate(`(${audit.captureDeviceUiSnapshot.toString()})(${JSON.stringify({ viewportWidth: width })})`);
    const derived = Object.fromEntries(SCHEMES.map(scheme => [`${scheme}Background`, pair[scheme]?.terminal?.canvas]));
    const base = audit.checkDeviceUiSnapshot(raw, { viewportWidth: width });
    // The driver attaches the pair to the raw snapshot, exactly as device-ui-browser.mjs does.
    const merged = audit.checkDeviceUiSnapshot({ ...raw, a11yExtension: pair }, { viewportWidth: width });
    state.width[width] = {
      pair, raw, derived, base, merged, computedTokens, cta,
      extension: audit.checkA11yExtension(pair, derived),
      elements: await evaluate(`document.querySelectorAll('*').length`),
    };
  }
});

after(async () => {
  try { state.socket?.close(); } catch { /* already closed */ }
  if (state.browser) {
    try { process.kill(-state.browser.pid, 'SIGKILL'); } catch { /* gone */ }
    try { state.browser.kill('SIGKILL'); } catch { /* gone */ }
  }
  // A kept-alive DevTools fetch would otherwise hold the static server open and leave node:test
  // waiting for handles after every assertion has already finished.
  state.server?.closeAllConnections?.();
  if (state.server) await new Promise(ok => state.server.close(ok));
  await delay(100);
});

const eachWidth = fn => WIDTHS.forEach(width => fn(state.width[width], width));
const checks = result => result.failures.map(failure => failure.check);
// The phone-width fix cleared the status/CTA link that used to be overlapped at 390px: it is
// now hit-tested and hittable at both widths, identified by its link rather than a font-dependent
// pixel width. The two 358x32 links inside the closed
// `details.local-mobile-menu > nav` were also occluded at 390 in both schemes; hiding the closed
// nav in panel.rs removed those phantom hit targets, so no menu links are occluded any more.
// Every headline check is clean and 1280 has zero failures. Any new or different failure fails the gate.
const MENU_OCCLUSIONS = 0;
const expectedExtension = width => (width === 390
  ? Array(SCHEMES.length * MENU_OCCLUSIONS).fill('hit-area-occluded') : []);

test('panel directory and Chromium are configured fail-closed', () => {
  assert.ok(existsSync(join(ROOT, PANEL_FILE)), 'rendered panel must exist');
  assert.ok(chrome, 'Chromium must resolve');
});

test('read-only server serves the rendered panel and its assets', async () => {
  const page = await (await fetch(state.url)).text();
  assert.match(page, /<html/i);
  assert.ok(state.width[390].elements > 100, 'the real device panel document was rendered');
});

test('base snapshot is captured from the real panel at both widths', () => {
  eachWidth(({ base }, width) => {
    assert.equal(base.metrics.viewportWidth, width);
    assert.equal(checks(base).includes('snapshot'), false);
    assert.equal(checks(base).includes('options'), false);
  });
});

test('rendered extension pair is well-formed at both widths', () => {
  eachWidth(({ extension }) => {
    assert.equal(checks(extension).includes('a11y-extension-snapshot'), false);
    assert.equal(checks(extension).includes('options'), false);
  });
});

test('each scheme reports the emulated scheme it was painted under', () => {
  eachWidth(({ pair }) => SCHEMES.forEach(scheme => assert.equal(pair[scheme].scheme, scheme)));
});

test('painted canvas tokens are real computed values, not default fallbacks', () => {
  eachWidth(({ pair, computedTokens }) => {
    for (const scheme of SCHEMES) {
      const canvas = pair[scheme].terminal.canvas;
      assert.ok(typeof canvas === 'string' && canvas.length > 0, `${scheme} canvas was measured`);
      assert.equal(canvas, computedTokens[scheme], `${scheme} canvas equals the page's computed token`);
    }
    assert.notEqual(pair.light.terminal.canvas, pair.dark.terminal.canvas);
  });
});

test('both schemes expose all sixteen xterm ANSI roles', () => {
  eachWidth(({ pair }) => SCHEMES.forEach(scheme =>
    assert.deepEqual(Object.keys(pair[scheme].terminal.ansi).sort(), [...ANSI_ROLES].sort())));
});

test('ANSI roles clear 4.5:1 against the painted canvas at both widths', () => {
  eachWidth(({ extension }) => {
    assert.equal(checks(extension).includes('terminal-ansi-contrast'), false);
    assert.equal(checks(extension).includes('terminal-ansi-paint'), false);
    assert.ok(extension.metrics.minAnsiContrast >= 4.5);
  });
});

test('ANSI check diverges from fixed defaults when the light canvas is dark', () => {
  eachWidth(({ pair }) => {
    const darkLight = { ...pair, light: { ...pair.light, terminal: { ...pair.light.terminal, canvas: '#1e1f22' } } };
    const fixed = audit.checkTerminalAnsiContrast(darkLight);
    const derived = audit.checkTerminalAnsiContrast(darkLight, {
      lightBackground: '#1e1f22', darkBackground: pair.dark.terminal.canvas,
    });
    // The light palette is dark ink: it passes on the fixed white default but fails on the
    // painted dark canvas, proving the checker uses the derived background from the real page.
    assert.equal(checks(fixed).includes('terminal-ansi-contrast'), false);
    assert.equal(checks(derived).includes('terminal-ansi-contrast'), true);
  });
});

test('disabled-text evidence cannot pass vacuously on the rendered page', () => {
  eachWidth(({ pair }) => {
    const nonVacuous = audit.checkDisabledTextContrast(pair, { minDisabledTextSamples: 1 });
    assert.equal(checks(nonVacuous).filter(name => name === 'disabled-text-evidence').length, 2);
  });
});

test('card radii are measured on real cards in both schemes', () => {
  eachWidth(({ pair }) => SCHEMES.forEach(scheme => assert.ok(pair[scheme].cardRadii.length > 0)));
});

test('card keys are stable across schemes', () => {
  eachWidth(({ pair }) => assert.deepEqual(
    pair.light.cardRadii.map(card => card.key), pair.dark.cardRadii.map(card => card.key)));
});

test('all four card corners match across schemes', () => {
  eachWidth(({ pair }) => {
    const byKey = new Map(pair.dark.cardRadii.map(card => [card.key, card.radius]));
    for (const card of pair.light.cardRadii) {
      for (const corner of ['topLeft', 'topRight', 'bottomLeft', 'bottomRight']) {
        assert.equal(card.radius[corner], byKey.get(card.key)[corner]);
      }
    }
  });
});

test('card-radius parity check has no failures', () => {
  eachWidth(({ extension }) => {
    assert.equal(checks(extension).includes('card-radius-parity'), false);
    assert.equal(checks(extension).includes('card-radius-evidence'), false);
    assert.ok(extension.metrics.cardRadiusCount > 0);
  });
});

test('hit areas are measured, not inferred from fixtures', () => {
  eachWidth(({ pair }) => SCHEMES.forEach(scheme => assert.ok(pair[scheme].hitAreas.length > 0)));
});

test('every hit area is genuinely hit-tested', () => {
  eachWidth(({ pair }) => SCHEMES.forEach(scheme =>
    assert.ok(pair[scheme].hitAreas.every(area => area.hitTested === true))));
});

test('no hit area is below 32px in either dimension', () => {
  eachWidth(({ extension }) => {
    assert.equal(checks(extension).includes('hit-area'), false);
    assert.equal(checks(extension).includes('hit-area-evidence'), false);
    assert.ok(extension.metrics.minHitDimension >= 32);
  });
});

test('desktop hit targets are unoccluded in both schemes', () => {
  const { pair, extension } = state.width[1280];
  assert.deepEqual(checks(extension), []);
  SCHEMES.forEach(scheme => assert.ok(pair[scheme].hitAreas.every(area => area.hittable === true)));
});

test('mobile status link is hittable and no menu links are occluded', () => {
  const { pair, cta } = state.width[390];
  // The CTA that used to be occluded at 390px is identified by its own link, not by a
  // 115-125px band: that band pinned a different ~117.6px control on the author's font stack
  // and found zero links on the CI runner, while the CTA itself is 127.875x32 here. Demand that
  // the live link is measured once, is a real >=32x32 tap target, and is hittable in both the
  // live DOM and the serialized snapshot; a missing or newly occluded CTA still fails.
  const status = SCHEMES.map(scheme => {
    const live = cta[scheme];
    assert.equal(live?.count, 1, `${scheme} must expose exactly one live-view CTA link`);
    const measured = pair[scheme].hitAreas.filter(area => area.selector === live.selector);
    assert.equal(measured.length, 1, `${scheme} live-view CTA must be measured once in the snapshot`);
    assert.deepEqual(
      { width: measured[0].width, height: measured[0].height },
      { width: live.width, height: live.height },
      `${scheme} live-view CTA measurement must match the live DOM`,
    );
    return measured[0];
  });
  SCHEMES.forEach((scheme, index) => {
    assert.ok(status[index].width >= 32 && status[index].height >= 32,
      `${scheme} status link must be a real tap target`);
    assert.equal(status[index].hitTested, true, `${scheme} status link was hit-tested`);
    assert.equal(cta[scheme].hittable, true, `${scheme} status link is hittable in the live DOM`);
    assert.equal(status[index].hittable, true, `${scheme} status link is no longer occluded`);
  });
  const occluded = SCHEMES.map(scheme => pair[scheme].hitAreas.filter(area => !area.hittable));
  assert.deepEqual(occluded.map(list => list.length), SCHEMES.map(() => MENU_OCCLUSIONS));
  assert.deepEqual(occluded[0].map(area => area.selector), occluded[1].map(area => area.selector));
  assert.ok(occluded[0].every(area => area.width >= 32 && area.height >= 32),
    'the pinned overlap is occlusion, not an undersized target');
  SCHEMES.forEach((scheme, index) => assert.ok(
    !occluded[index].some(area => area.selector === status[index].selector),
    `${scheme} live-view CTA must never be one of the occluded links`,
  ));
});

test('the aggregate extension result contains only the measured failures', () => {
  eachWidth(({ extension }, width) => assert.deepEqual(checks(extension), expectedExtension(width)));
});

test('canvas-derived backgrounds are used by the node-side checks', () => {
  eachWidth(({ pair, derived, extension }) => {
    assert.equal(derived.lightBackground, pair.light.terminal.canvas);
    assert.equal(derived.darkBackground, pair.dark.terminal.canvas);
    assert.ok(extension.metrics.minAnsiContrastLight >= 4.5);
    assert.ok(extension.metrics.minAnsiContrastDark >= 4.5);
  });
});

test('checkDeviceUiSnapshot merges the pair into metrics and failures', () => {
  eachWidth(({ base, merged, extension }) => {
    assert.ok(merged.metrics.a11yExtension, 'the driver payload is scored by the base check');
    assert.deepEqual(checks(merged), [...checks(base), ...checks(extension)]);
    assert.deepEqual(merged.metrics.a11yExtension, extension.metrics);
  });
});

test('the base gate still reports its own real panel findings', () => {
  eachWidth(({ base }) => {
    assert.equal(base.metrics.h1Count, 1);
    assert.equal(base.metrics.mainCount, 1);
    assert.ok(base.metrics.textCount > 0);
    assert.ok(Array.isArray(base.failures));
  });
});

test('derived metrics satisfy the fixed thresholds', () => {
  eachWidth(({ extension }) => {
    assert.ok(extension.metrics.minAnsiContrast >= 4.5);
    assert.ok(extension.metrics.cardRadiusCount > 0);
    assert.ok(extension.metrics.minHitDimension >= 32);
  });
});

test('malformed evidence and invalid options still fail closed', () => {
  eachWidth(({ pair }) => {
    assert.equal(checks(audit.checkA11yExtension({ light: pair.light })).includes('a11y-extension-snapshot'), true);
    assert.equal(checks(audit.checkA11yExtension(pair, { minHit: 0 })).includes('options'), true);
    assert.equal(JSON.stringify(audit.checkA11yExtension(pair)).includes('secret'), false);
  });
});
