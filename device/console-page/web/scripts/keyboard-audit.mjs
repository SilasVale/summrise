#!/usr/bin/env node
// The console's keyboard audit, measured with real key presses in a real browser.
//
//   node scripts/keyboard-audit.mjs
//
// For each of the ten destinations at 1280 and 390 it walks the page with Tab from the top and
// records every stop: the element's accessible name, whether it is visible, and whether a focus
// ring is drawn. It reports:
//
//   * a first Tab stop that is not the skip link, or a skip link that does not reach <main>;
//   * a focused element that is invisible, off-screen or inside aria-hidden;
//   * a focused element with no visible focus indicator;
//   * a focus trap outside a dialog (a walk that cannot reach the rest of the document);
//   * an interactive control that is in no tab order (role/onClick without tabindex);
//   * tab strips whose arrow keys, Home and End move nothing;
//   * a dialog (Connect, Rename, Remove) whose focus does not enter, escapes on Tab, does not
//     close on Escape, or is not returned to the opener;
//   * the phone navigation drawer: focus entry, Tab containment, Escape and focus return.
//
// The fixture is the a11y audit's: `scripts/a11y-audit.mjs` copied it from the screenshot harness
// for the same reason this file copies it from that one - importing a top-level script would run
// its whole pass. The harness serves `dist/index.html`, so build the page first.
//
// One line per finding: destination | width | issue | severity | element | suggestion. Exit 1 when
// anything above P3 remains (P3 is the accepted-pattern observation, such as a clipped file input
// whose visible label draws the ring).

import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { readFileSync } from 'node:fs';
import http from 'node:http';
import { createRequire } from 'node:module';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const DIST_INDEX = path.join(WEB, 'dist', 'index.html');

// ---------------------------------------------------------------------------------------------
// Playwright resolution, the same candidates `scripts/screenshot.mjs` uses. The browser is a tool
// on the machine, not an application dependency, so this script never installs one.
// ---------------------------------------------------------------------------------------------

const require = createRequire(import.meta.url);
const PLAYWRIGHT_CANDIDATES = [
  process.env.PLAYWRIGHT_CORE_DIR &&
    path.join(process.env.PLAYWRIGHT_CORE_DIR, 'node_modules', 'playwright-core'),
  process.env.PLAYWRIGHT_CORE_DIR,
  'playwright-core',
  'playwright',
  '/home/zss/summrise/agent/resources/panel-react/node_modules/playwright-core',
  path.join(WEB, 'node_modules', 'playwright-core')
].filter(Boolean);

let playwright = null;
for (const candidate of PLAYWRIGHT_CANDIDATES) {
  try {
    playwright = require(candidate);
    break;
  } catch {
    /* try the next candidate */
  }
}
if (!playwright) {
  console.error(
    'a11y-audit: no Playwright found. Set PLAYWRIGHT_CORE_DIR to the package directory, or NODE_PATH.'
  );
  console.error(`a11y-audit: tried:\n  ${PLAYWRIGHT_CANDIDATES.join('\n  ')}`);
  process.exit(2);
}

// ---------------------------------------------------------------------------------------------
// Fixtures. The audit does not photograph the pages, so this is the smallest console that renders
// them: two machines (one offline), a mixed audit with an openable row, the tool catalogue, one
// plugin, two tokens, and empty device answers. The ids are stable so a selector in the report can
// be reproduced.
// ---------------------------------------------------------------------------------------------

const NOW = Date.now();
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const GIB = 1024 ** 3;

function hexId(label) {
  return createHash('sha256').update(`summrise-a11y-audit:${label}`).digest('hex');
}

const DEVICE = {
  workshop: hexId('device/workshop'),
  attic: hexId('device/attic'),
  studio: hexId('device/studio')
};
const TOKEN = {
  workshop: hexId('token/workshop'),
  fleet: hexId('token/fleet')
};

const TOOL_NAMES = [
  'files.read',
  'files.write',
  'files.mkdir',
  'files.list',
  'memory.append',
  'memory.search',
  'terminal.create',
  'terminal.write',
  'terminal.read',
  'terminal.close',
  'terminal.list',
  'terminal.screen',
  'browser.list',
  'browser.open',
  'browser.navigate',
  'browser.eval',
  'browser.screenshot',
  'browser.close',
  'browser.shutdown',
  'monitor.add',
  'monitor.remove',
  'monitor.list',
  'monitor.probe',
  'monitor.status',
  'runs.exec',
  'runs.list',
  'runs.get',
  'system.process_list',
  'system.process_kill',
  'system.net_test',
  'host.facts',
  'screen.capture',
  'state.get',
  'plugins.list',
  'plugins.inspect',
  'plugins.add',
  'plugins.remove',
  'plugins.restart',
  'plugins.logs'
];

const DESTRUCTIVE = new Set([
  'files.write',
  'terminal.create',
  'terminal.write',
  'browser.open',
  'browser.navigate',
  'browser.eval',
  'runs.exec',
  'system.process_kill',
  'plugins.add',
  'plugins.remove',
  'plugins.restart'
]);

const DEVICES = [
  {
    id: DEVICE.workshop,
    name: 'workshop',
    online: true,
    version: '0.3.42',
    last_seen_ms: NOW - 12_000,
    last_frame_ms: NOW - 12_000,
    registered_at_ms: NOW - 41 * 24 * HOUR,
    // The day `/fleet` counted in the audit's newest window: the row states it on its muted line.
    today: { client_calls: 283, failed: 38 },
    last_attempt: null,
    // The console's own channel pair: the machine's channel closed and reopened 41 minutes later.
    // The recovery line beside the start states it; it is text, so the audit expects no new control
    // and no new tab stop from it (audit-44 F12).
    last_outage: { away_ms: 41 * MINUTE, back_at_ms: NOW - 3 * HOUR },
    // The device's own account of its last start, as the host frame carries it. The line it draws
    // is text, not a control: the audit still finds no unnamed button and no extra tab stop.
    update: {
      current: '0.3.42',
      verdict: { outcome: 'ok', detail: 'started 0.3.42' },
      last_update: { to: '0.3.42', outcome: 'applied', at_ms: NOW - 2 * 86_400 }
    },
    host: {
      os: { name: 'Windows 11 Pro', version: '10.0.26100', arch: 'x86_64' },
      machine: 'DESKTOP-WORKSHOP',
      uptime_s: 3 * 86_400 + 4 * 3_600,
      cpu: { cores: 16 },
      memory: { total_bytes: 64 * GIB, available_bytes: 27 * GIB },
      disks: [{ name: 'C:', total_bytes: 1024 * GIB, free_bytes: 312 * GIB }],
      sessions: [{ id: 2, user: 'operator', state: 'active' }],
      helper: { registered: true, pid: 4812, session: 2 },
      // This app's own boot journal: its newest entry is when the running process started. The
      // applied answer two days ago (above) belongs to this start, so the row draws the start with
      // its age and the answer's age beside it; the studio machine has no journal and draws no
      // start rather than borrow a time.
      restarts: [
        { at_ms: NOW - 3 * 86_400_000, version: '0.3.42', channel: 'stable', pid: 4210 }
      ],
      update: null
    }
  },
  {
    id: DEVICE.attic,
    name: 'attic',
    online: true,
    version: '0.3.42',
    last_seen_ms: NOW - 38_000,
    last_frame_ms: NOW - 38_000,
    registered_at_ms: NOW - 12 * 24 * HOUR,
    today: { client_calls: 11, failed: 0 },
    last_attempt: null,
    host: {
      os: { name: 'Ubuntu', version: '24.04.1 LTS', arch: 'x86_64' },
      machine: 'attic',
      uptime_s: 11 * 86_400,
      cpu: { cores: 8 },
      memory: { total_bytes: 16 * GIB, available_bytes: 9 * GIB },
      disks: [{ name: '/', total_bytes: 512 * GIB, free_bytes: 241 * GIB }],
      sessions: [],
      helper: { registered: false, pid: null, session: null },
      update: null
    }
  },
  {
    id: DEVICE.studio,
    name: 'studio',
    online: false,
    version: '0.3.30',
    last_seen_ms: NOW - 3 * HOUR,
    last_frame_ms: NOW - 3 * HOUR,
    registered_at_ms: NOW - 80 * 24 * HOUR,
    today: { client_calls: 84, failed: 2 },
    last_attempt: null,
    // The incident's shape: a machine went silent, and its own last story says what happened to the
    // update. It sent no host facts, so there is no boot journal to prove the refusal belongs to
    // this start; the page shows the silence and draws no undated update sentence beside it.
    update: {
      current: '0.3.30',
      verdict: { outcome: 'ok', detail: 'started 0.3.30' },
      last_update: { to: '0.3.31', outcome: 'refused', at_ms: NOW - 3 * HOUR - 60_000 }
    },
    host: null
  }
];

function liveToolsFor(deviceId) {
  const names = deviceId === DEVICE.studio ? [] : TOOL_NAMES;
  return names.map((name) => ({
    name,
    description: `${name} on this machine`,
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
    source: 'builtin',
    capability: name.split('.')[0],
    destructive: DESTRUCTIVE.has(name)
  }));
}

const PLUGINS = [
  {
    id: 'com.example.hello',
    namespace: 'hello',
    name: 'Hello',
    version: '0.1.0',
    description: 'Two friendly tools, and the reference for writing a plugin.',
    state: 'running',
    tools: 2,
    path: 'C:\\dev\\plugins\\hello',
    last_error: null
  },
  {
    id: 'com.example.image',
    namespace: 'image',
    name: 'Image',
    version: '0.2.1',
    description: 'Resize an image on the machine.',
    state: 'failed',
    tools: 0,
    path: 'C:\\work\\image-tools\\plugin',
    last_error: 'initialize timed out after 10s'
  }
];

const TOKENS = [
  {
    id: TOKEN.workshop,
    name: 'workshop-dsh',
    device_id: DEVICE.workshop,
    tools: ['files.list', 'files.read', 'terminal.list', 'runs.list'],
    allow_destructive: false,
    created_at_ms: NOW - 12 * 24 * HOUR,
    last_used_ms: NOW - 4 * MINUTE,
    expires_at_ms: null
  },
  {
    id: TOKEN.fleet,
    name: 'dsh-fleet',
    device_id: '',
    device_ids: [DEVICE.workshop, DEVICE.attic],
    tools: ['files.list', 'runs.list'],
    allow_destructive: false,
    created_at_ms: NOW - 2 * 24 * HOUR,
    last_used_ms: null,
    expires_at_ms: null
  }
];

/** One audit line. The evidence on two of them is what makes the row a disclosure. */
function auditLine(agoMs, overrides) {
  return {
    ts_ms: NOW - agoMs,
    kind: 'mcp',
    status: 200,
    device_id: DEVICE.workshop,
    sentence: 'Used a tool',
    // A proxied row is a client's call unless it says otherwise; the operator actions below name
    // no caller at all.
    caller: 'client',
    ...overrides
  };
}

const AUDIT = [
  // The console's own read: in the record and in the timeline, marked with its quiet word.
  auditLine(30_000, {
    tool: 'terminal.list',
    sentence: 'Listed the terminal sessions',
    caller: 'console'
  }),
  auditLine(40_000, {
    tool: 'runs.exec',
    detail: 'run r-1 exited 0 in 42 ms',
    sentence: 'Ran `echo hello`',
    live: true,
    evidence: { command: 'echo', args: ['hello'], cwd: '.', output: 'hello\n' }
  }),
  auditLine(2 * MINUTE, {
    tool: 'terminal.write',
    sentence: 'Typed into a terminal',
    live: true,
    evidence: { session: 'shot-pty-1', input: 'dir\n' }
  }),
  auditLine(5 * MINUTE, {
    tool: 'files.list',
    detail: 'error',
    sentence: 'Listed a folder',
    evidence: { path: '' }
  }),
  auditLine(8 * MINUTE, {
    tool: 'memory.search',
    detail: 'jsonrpc error -32002',
    status: 200,
    sentence: 'Searched its memory',
    evidence: { query: 'deploy', output: 'no memory matches' }
  }),
  auditLine(13 * MINUTE, {
    tool: 'state.get',
    sentence: 'Read the machine\u2019s state',
    evidence: { output: '{"state":"ok"}' }
  }),
  auditLine(21 * MINUTE, {
    kind: 'grant',
    tool: null,
    detail: 'allow_destructive=false',
    sentence: 'Issued a grant',
    caller: null
  })
];

const SESSION = { authenticated: true, email: 'operator@summrise.test', via: 'token' };
const HEALTH = { version: '0.3.218', devices: DEVICES.length };
const MESH = { configured: true, broker: 'https://mesh.summrise.test' };
const CONNECTIONS = { [DEVICE.workshop]: [], [DEVICE.attic]: [], [DEVICE.studio]: [] };

const ICON_B64 =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=';
const iconPng = Buffer.from(ICON_B64, 'base64');

const indexHtml = await readFile(DIST_INDEX).catch((error) => {
  console.error(`a11y-audit: cannot read ${DIST_INDEX}: ${error.message}`);
  console.error('a11y-audit: build the page first: cd device/console-page/web && npm run build');
  process.exit(2);
});

async function startServer() {
  const server = http.createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1');
    if (request.method === 'GET' && (url.pathname === '/' || url.pathname === '/index.html')) {
      response.writeHead(200, {
        'content-type': 'text/html; charset=utf-8',
        'cache-control': 'no-store'
      });
      response.end(indexHtml);
      return;
    }
    if (
      request.method === 'GET' &&
      (url.pathname === '/assets/icon.png' || url.pathname === '/favicon.ico')
    ) {
      response.writeHead(200, { 'content-type': 'image/png', 'cache-control': 'no-store' });
      response.end(iconPng);
      return;
    }
    response.writeHead(404, { 'content-type': 'text/plain; charset=utf-8' });
    response.end('not found');
  });

  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      server.off('error', reject);
      resolve();
    });
  });
  const address = server.address();
  if (!address || typeof address === 'string') throw new Error('the loopback server has no port');
  return { server, origin: `http://127.0.0.1:${address.port}` };
}

async function stopServer(server) {
  if (!server) return;
  await new Promise((resolve) => {
    server.close(() => resolve());
    if (typeof server.closeAllConnections === 'function') server.closeAllConnections();
  });
}

function json(body, status = 200) {
  return { status, body };
}

function bodyOf(request) {
  try {
    return request.postDataJSON() ?? {};
  } catch {
    return {};
  }
}

function replyFor(request, url) {
  const method = request.method();
  const pathname = url.pathname;

  if (method === 'GET' && pathname === '/session') return json(SESSION);
  if (method === 'GET' && pathname === '/health') return json(HEALTH);
  if (method === 'GET' && pathname === '/fleet') return json(DEVICES);
  // The fleet's installer door, so the audit measures the link and the muted facts line the fleet
  // actually draws (a fixture hole would hide the block and audit a state the page never shows).
  if (method === 'GET' && pathname === '/installer') {
    return json({
      available: true,
      filename: 'SummriseSetup-0.3.280.exe',
      version: '0.3.280',
      size_bytes: 6_638_339,
      sha256: '26d39c12' + 'ab'.repeat(28)
    });
  }
  if (method === 'GET' && pathname === '/audit/day') {
    // The audit's day, by the page's four buckets: boundaries are not calls, a poll is its own
    // bucket, and a failed row is status 400+ or a JSON-RPC error inside a 200.
    const start = new Date(NOW);
    start.setHours(0, 0, 0, 0);
    const day = {
      client_calls: 0,
      failed: 0,
      console: 0,
      console_failed: 0,
      poll: 0,
      poll_failed: 0,
      unattributed: 0,
      unattributed_failed: 0
    };
    for (const line of AUDIT) {
      if (line.ts_ms < start.getTime()) continue;
      const failed =
        line.status >= 400 || String(line.detail ?? '').startsWith('jsonrpc error');
      if (line.kind === 'poll') {
        day.poll += 1;
        if (failed) day.poll_failed += 1;
      } else if (line.caller === 'client' || (line.caller == null && line.token_id != null)) {
        day.client_calls += 1;
        if (failed) day.failed += 1;
      } else if (line.caller === 'console') {
        day.console += 1;
        if (failed) day.console_failed += 1;
      } else {
        day.unattributed += 1;
        if (failed) day.unattributed_failed += 1;
      }
    }
    return json(day);
  }
  // The file the audit window reads. The page draws one muted line from it beside the cap
  // sentence; the audit measures the same line a person reads.
  if (method === 'GET' && pathname === '/audit/source') {
    return json({
      file: 'audit.jsonl',
      bytes: 8_808_038,
      oldest_ts_ms: NOW - 3 * 24 * HOUR,
      newest_ts_ms: NOW,
      max_bytes: 8 * 1024 * 1024,
      rotations: 1,
      rotated: { file: 'audit.1.jsonl', oldest_ts_ms: NOW - 5 * 24 * HOUR }
    });
  }
  if (method === 'GET' && pathname === '/audit') {
    const raw = Number(url.searchParams.get('limit') ?? 20);
    const limit = Number.isFinite(raw) ? Math.max(0, Math.min(Math.trunc(raw), 1000)) : 20;
    return json(AUDIT.slice(0, limit));
  }
  if (method === 'GET' && pathname === '/events') {
    const lines = AUDIT.slice(0, 6).reverse();
    return { status: 200, sse: `event: snapshot\ndata: ${JSON.stringify({ lines })}\n\n` };
  }
  if (method === 'GET' && pathname === '/denials') return json([]);
  // The static registry carries each tool's destructive flag. The fleet token form has no live
  // catalogue to read, so these are the flags it counts.
  if (method === 'GET' && pathname === '/tools')
    return json(TOOL_NAMES.map((name) => ({ name, destructive: DESTRUCTIVE.has(name) })));
  if (method === 'GET' && pathname === '/mesh') return json(MESH);
  if (pathname === '/tokens' && method === 'GET') return json(TOKENS);
  if (/^\/tokens\/[^/]+$/.test(pathname) && method === 'DELETE') return { status: 204 };

  const liveTools = /^\/fleet\/([^/]+)\/tools$/.exec(pathname);
  if (liveTools && method === 'GET') {
    const id = decodeURIComponent(liveTools[1]);
    if (id === DEVICE.studio) {
      return json(
        { error: 'device_offline', message: 'this machine is not connected' },
        503
      );
    }
    return json({ tools: liveToolsFor(id) });
  }

  const fleet = /^\/fleet\/([^/]+)(?:\/(name|connections|mesh))?$/.exec(pathname);
  if (fleet) {
    const deviceId = decodeURIComponent(fleet[1]);
    const leaf = fleet[2];
    if (method === 'DELETE' && !leaf) return { status: 204 };
    if (leaf === 'connections' && method === 'GET') return json(CONNECTIONS[deviceId] ?? []);
    if (leaf === 'name' && method === 'POST') {
      return json({ id: deviceId, name: bodyOf(request).name ?? null });
    }
    if (leaf === 'mesh' && method === 'GET') {
      return json({ configured: true, reachable: true, candidates: 2 });
    }
    return null;
  }

  if (method === 'POST' && pathname === '/mcp') {
    const body = bodyOf(request);
    const deviceId = body?.device_id;
    const name = body?.request?.params?.name;
    if (deviceId === DEVICE.studio) {
      return json({ error: 'device reconnecting', retry_after_ms: 1000 }, 503);
    }
    if (name === 'terminal.list') {
      return json({ result: { content: [{ type: 'text', text: '[]' }] } });
    }
    if (name === 'system.process_list') {
      return json({ result: { content: [{ type: 'text', text: '[]' }] } });
    }
    if (name === 'monitor.list') {
      // Watched services are Home's and the machine page's summary; none are configured in this
      // fixture, which is the truthful empty state (the shape is monitorApi.readMonitors' contract).
      return json({
        result: {
          content: [
            { type: 'text', text: JSON.stringify({ ok: true, interval_secs: 15, targets: [] }) }
          ]
        }
      });
    }
    if (name === 'browser.list') {
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify([
                { id: 'tab-1', url: 'https://example.test/', title: 'Example', type: 'page' }
              ])
            }
          ]
        }
      });
    }
    if (name === 'browser.screenshot') {
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify({ data: ICON_B64, bytes: 68, width: 1, height: 1 })
            }
          ]
        }
      });
    }
    if (name === 'files.list') {
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify([
                { name: 'docs', kind: 'directory', len: 0 },
                { name: 'notes.txt', kind: 'file', len: 12 }
              ])
            }
          ]
        }
      });
    }
    if (name === 'runs.list') {
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify([
                {
                  id: 'r-1',
                  command: 'echo',
                  args: ['hello'],
                  cwd: '.',
                  exit_code: 0,
                  timed_out: false,
                  duration_ms: 42,
                  started_at_ms: NOW - 5 * MINUTE,
                  stdout_bytes: 6,
                  stderr_bytes: 0
                }
              ])
            }
          ]
        }
      });
    }
    if (name === 'plugins.list') {
      const plugins = deviceId === DEVICE.workshop ? PLUGINS : [];
      return json({ result: { content: [{ type: 'text', text: JSON.stringify(plugins) }] } });
    }
    return null;
  }

  return null;
}

async function installPage(page, origin) {
  await page.route('**/*', async (route) => {
    const request = route.request();
    let url;
    try {
      url = new URL(request.url());
    } catch {
      await route.abort('blockedbyclient').catch(() => {});
      return;
    }
    if (url.origin !== origin) {
      await route.abort('blockedbyclient').catch(() => {});
      return;
    }
    if (
      url.pathname === '/' ||
      url.pathname === '/index.html' ||
      url.pathname === '/assets/icon.png' ||
      url.pathname === '/favicon.ico'
    ) {
      await route.continue();
      return;
    }
    const reply = replyFor(request, url);
    if (reply) {
      const headers = { 'cache-control': 'no-store' };
      if (reply.status === 204) {
        await route.fulfill({ status: 204, headers });
      } else if (reply.sse !== undefined) {
        await route.fulfill({
          status: reply.status,
          headers: { ...headers, 'content-type': 'text/event-stream' },
          body: reply.sse
        });
      } else {
        await route.fulfill({
          status: reply.status,
          headers: { ...headers, 'content-type': 'application/json; charset=utf-8' },
          body: JSON.stringify(reply.body)
        });
      }
      return;
    }
    // An API route this audit did not stub is a hole in the fixture, not a page state: fail loudly
    // rather than audit a page that is stuck on "Reading…".
    const api =
      /^\/(session|auth|logout|fleet|audit|denials|health|tokens|tools|mesh|enroll|grants|mcp|mcp\/all|events)(\/|$)/.test(
        url.pathname
      );
    if (api) {
      // Name the MCP tool too: `/mcp` carries many tools behind one path, and "no fixture for
      // POST /mcp" alone does not say which answer the audit is missing.
      let tool = '';
      try {
        tool = bodyOf(request)?.request?.params?.name ?? '';
      } catch {
        /* not a JSON body */
      }
      console.error(
        `a11y-audit: no fixture for ${request.method()} ${url.pathname}${tool ? ` (${tool})` : ''}`
      );
      await route.fulfill({
        status: 500,
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ error: 'a11y_audit_fixture_missing' })
      });
      return;
    }
    await route.continue();
  });
}

// ---------------------------------------------------------------------------------------------
// Navigation. The same rail titles the screenshot harness uses; a page is only measured once its
// own content is on screen, not while it still says "Reading…".
// ---------------------------------------------------------------------------------------------

const settle = (page, ms = 250) => page.waitForTimeout(ms);

async function rail(page, label) {
  if (label === 'Device') {
    // The machine destination is the rail's context group, and its title becomes the selected
    // machine's name once one is chosen (Rail.tsx), so the group is the stable handle. A device
    // page's single aria-current marker belongs to its machine tab, not to the global rail.
    await page.locator('nav.rail .rail-context button').click();
    await page.locator('.device-page').waitFor({ state: 'visible', timeout: 5_000 });
    await page
      .locator('nav.device-tabs button[aria-current="page"]')
      .waitFor({ state: 'visible', timeout: 5_000 });
    await settle(page);
    return;
  }
  await page.locator(`nav.rail button[title=${JSON.stringify(label)}]`).click();
  await page.waitForFunction(
    ({ label }) => {
      const active = document.querySelector('nav.rail .rail-btn[aria-current="page"]');
      return active !== null && active.getAttribute('title') === label;
    },
    { label },
    { timeout: 5_000 }
  );
  await settle(page);
}

async function deviceTab(page, label) {
  await page.locator('nav.device-tabs').getByRole('button', { name: label, exact: true }).click();
  await settle(page);
}

async function boot(page, origin) {
  const response = await page.goto(origin + '/', {
    waitUntil: 'domcontentloaded',
    timeout: 30_000
  });
  if (!response || !response.ok()) {
    throw new Error(`GET / answered ${response ? response.status() : 'nothing'}`);
  }
  // The shell's navigation is the sidebar at wide widths and the bottom tab bar on a phone; the
  // a11y audit only ever ran wide, so its boot names the rail. Wait for whichever is shown.
  await page.waitForFunction(
    () => {
      const shown = (el) => el !== null && el.getClientRects().length > 0;
      return shown(document.querySelector('nav.rail')) || shown(document.querySelector('nav.mobile-tabbar'));
    },
    null,
    { timeout: 10_000 }
  );
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({
    state: 'visible',
    timeout: 10_000
  });
  // Home's default view is the dashboard: one work card per machine. The searchable table of
  // `.fleet-row`s lives on the Machines destination, so the dashboard's cards are what proves the
  // fleet read landed here.
  await page.waitForFunction(
    () => document.querySelectorAll('.machine-work-card').length > 0,
    null,
    { timeout: 10_000 }
  );
  await settle(page, 400);
}

// ---------------------------------------------------------------------------------------------
// Keyboard measurement
//
// Everything below is measured with REAL key presses in Chromium: a synthetic KeyboardEvent
// moves nothing, so the walk presses Tab and reads `document.activeElement` after each one.
// ---------------------------------------------------------------------------------------------

const findings = [];
const notes = [];

/** One row of the issue list: destination | width | issue | severity | element | suggestion. */
function finding(destination, width, issue, severity, element, detail, suggestion) {
  findings.push({ destination, width, issue, severity, element, detail, suggestion });
}

function note(text) {
  notes.push(text);
}

/**
 * Put the sequential focus navigation starting point at the top of the document.
 *
 * Blur alone does not: the browser remembers where the last focused element was, so the next Tab
 * continues from there (the first draft measured the rail's content, not the page). Focusing the
 * body with tabindex=-1 moves that point to the document's start; the attribute is removed after
 * the walk, and -1 keeps the body itself out of the Tab order while it is there.
 */
async function resetFocus(page) {
  await page.evaluate(() => {
    window.scrollTo(0, 0);
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    document.body.setAttribute("tabindex", "-1");
    document.body.focus();
  });
}

// The stable, unique identity of an element: its nth-child path from <body>. Used as the walk's
// key so a stop recorded while focused can be compared with the snapshot taken before the walk.
function describeFocus() {
  const el = document.activeElement;
  if (!el || el === document.body || el === document.documentElement) return null;
  const path = [];
  let node = el;
  while (node && node.nodeType === 1 && node !== document.body) {
    const parent = node.parentElement;
    if (!parent) break;
    const index = [...parent.children].indexOf(node);
    path.unshift(`${node.tagName.toLowerCase()}:nth-child(${index + 1})`);
    node = parent;
  }
  const key = path.join(">");
  const cls =
    typeof el.className === "string"
      ? el.className.split(/\s+/).filter(Boolean).slice(0, 3).join(".")
      : "";
  const selector = el.tagName.toLowerCase() + (el.id ? `#${el.id}` : "") + (cls ? `.${cls}` : "");
  const accessibleText = (el.getAttribute("aria-label") || el.textContent || el.getAttribute("title") || "")
    .replace(/\s+/g, " ")
    .trim();
  const name = accessibleText.slice(0, 70);
  const style = getComputedStyle(el);
  const rect = el.getBoundingClientRect();
  let visible = true;
  try {
    visible = el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
  } catch {
    visible = rect.width > 0 && rect.height > 0;
  }
  if (visible && (rect.width === 0 || rect.height === 0)) visible = false;
  // A focused element the browser left outside the viewport is not seen, whatever its opacity:
  // xterm's helper textarea is the measured case (opacity 1, parked at -9999em).
  const onScreen =
    rect.bottom > 0 && rect.right > 0 && rect.top < window.innerHeight && rect.left < window.innerWidth;
  // The focus indicator: the element's own outline/shadow, or a container that draws one while
  // it holds focus (:focus-within). The terminal's textarea is the measured case: the ring is on
  // `.term-host`, not on the offscreen textarea that actually receives the keys.
  let ring =
    (style.outlineStyle !== "none" && parseFloat(style.outlineWidth) > 0) || style.boxShadow !== "none";
  let ringOn = ring ? selector : null;
  if (!ring) {
    let branch = el.parentElement;
    for (let depth = 0; branch && depth < 6; depth += 1, branch = branch.parentElement) {
      const branchStyle = getComputedStyle(branch);
      if (branchStyle.outlineStyle !== "none" && parseFloat(branchStyle.outlineWidth) > 0) {
        ring = true;
        ringOn = branch.className ? `${branch.tagName.toLowerCase()}.${String(branch.className).split(/\s+/)[0]}` : branch.tagName.toLowerCase();
        break;
      }
    }
  }
  return {
    key,
    selector,
    name,
    tag: el.tagName.toLowerCase(),
    role: el.getAttribute("role"),
    className: typeof el.className === "string" ? el.className : "",
    visible,
    onScreen,
    ariaHidden: el.closest('[aria-hidden="true"]') !== null,
    ring,
    ringOn,
    outline: `${style.outlineStyle} ${style.outlineWidth}`,
    inDialog: el.closest('[role="dialog"]') !== null,
    rect: {
      top: Math.round(rect.top + window.scrollY),
      left: Math.round(rect.left + window.scrollX),
      width: Math.round(rect.width),
      height: Math.round(rect.height)
    }
  };
}

// Every element the browser will stop on, in sequential order (positive tabindex first, then DOM
// order). The same rules the Modal uses to decide a dialog's own stops.
function tabbableSnapshot() {
  const isVisible = (el) => {
    if (!(el instanceof HTMLElement) && el.tagName !== "SVG") return false;
    if (el.closest("[hidden]") !== null) return false;
    if (el.getAttribute("aria-hidden") === "true") return false;
    let ok = true;
    try {
      ok = el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    } catch {
      /* an older engine: fall through to the rect */
    }
    if (!ok) return false;
    const rect = el.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  };
  const inClosedDetails = (el) => {
    for (let branch = el; branch; branch = branch.parentElement) {
      if (branch.tagName === "DETAILS" && !branch.hasAttribute("open")) {
        const summary = [...branch.children].find((child) => child.tagName === "SUMMARY");
        if (!summary?.contains(el)) return true;
      }
    }
    return false;
  };
  const tabbable = (el) => {
    if (!isVisible(el)) return false;
    if (el.disabled === true) return false;
    if (el.closest("[inert]") !== null) return false;
    if (el.getAttribute("aria-hidden") === "true") return false;
    if (inClosedDetails(el)) return false;
    const tabindex = el.getAttribute("tabindex");
    if (tabindex !== null) {
      const value = Number(tabindex);
      return Number.isFinite(value) && value >= 0;
    }
    const tag = el.tagName;
    if (tag === "BUTTON" || tag === "SELECT" || tag === "TEXTAREA" || tag === "SUMMARY") return true;
    if (tag === "A") return el.hasAttribute("href");
    if (tag === "INPUT") {
      if (el.type === "hidden") return false;
      if (el.type === "radio") return el.checked;
      return true;
    }
    return false;
  };
  const all = [...document.querySelectorAll("*")].filter(tabbable);
  const positive = all
    .filter((el) => Number(el.getAttribute("tabindex")) > 0)
    .sort((a, b) => Number(a.getAttribute("tabindex")) - Number(b.getAttribute("tabindex")) || all.indexOf(a) - all.indexOf(b));
  const ordered = [...positive, ...all.filter((el) => !positive.includes(el))];
  return ordered.map((el) => {
    const path = [];
    let node = el;
    while (node && node.nodeType === 1 && node !== document.body) {
      const parent = node.parentElement;
      if (!parent) break;
      const index = [...parent.children].indexOf(node);
      path.unshift(`${node.tagName.toLowerCase()}:nth-child(${index + 1})`);
      node = parent;
    }
    const cls = typeof el.className === "string" ? el.className.split(/\s+/).filter(Boolean).slice(0, 3).join(".") : "";
    const text = (el.getAttribute("aria-label") || el.textContent || el.getAttribute("title") || "")
      .replace(/\s+/g, " ")
      .trim()
      .slice(0, 70);
    return {
      key: path.join(">"),
      selector: el.tagName.toLowerCase() + (el.id ? `#${el.id}` : "") + (cls ? `.${cls}` : ""),
      name: text,
      tag: el.tagName.toLowerCase(),
      inDialog: el.closest('[role="dialog"]') !== null
    };
  });
}

// Controls that are interactive on screen but reachable by no key: the missing tab stops.
function missingStops() {
  const visible = (el) => {
    try {
      return el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    } catch {
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0;
    }
  };
  const tabbable = (el) => {
    if (el.closest("[inert]") !== null) return false;
    const tabindex = el.getAttribute("tabindex");
    if (tabindex !== null) return Number(tabindex) >= 0;
    if (["BUTTON", "SELECT", "TEXTAREA", "SUMMARY"].includes(el.tagName)) return !el.disabled;
    if (el.tagName === "A") return el.hasAttribute("href");
    if (el.tagName === "INPUT") return el.type !== "hidden";
    return false;
  };
  const path = (el) => {
    const parts = [];
    let node = el;
    while (node && node.nodeType === 1 && node !== document.body) {
      const parent = node.parentElement;
      if (!parent) break;
      parts.unshift(`${node.tagName.toLowerCase()}:nth-child(${[...parent.children].indexOf(node) + 1})`);
      node = parent;
    }
    const cls = typeof el.className === "string" ? el.className.split(/\s+/).filter(Boolean).slice(0, 2).join(".") : "";
    return { key: parts.join(">"), selector: el.tagName.toLowerCase() + (el.id ? `#${el.id}` : "") + (cls ? `.${cls}` : "") };
  };
  const named = (el) => (el.getAttribute("aria-label") || el.textContent || "").replace(/\s+/g, " ").trim().slice(0, 60);
  const reactProps = (el) => {
    for (const key of Object.keys(el)) if (key.startsWith("__reactProps$")) return el[key];
    return null;
  };
  const out = [];
  const rovingGroupReachable = (el) => {
    const group = el.closest('[role="tablist"], [role="radiogroup"], [role="toolbar"]');
    if (group === null) return false;
    return [...group.querySelectorAll('[role="tab"], [role="radio"], button')].some((member) => tabbable(member));
  };
  for (const el of document.querySelectorAll('[role="button"], [role="tab"], [role="switch"], [role="checkbox"], [role="link"], [aria-expanded]')) {
    if (!visible(el) || tabbable(el) || rovingGroupReachable(el)) continue;
    const { key, selector } = path(el);
    out.push({ key, selector, name: named(el), why: `role="${el.getAttribute("role") ?? "aria-expanded"}" control is not focusable (tabindex=${el.getAttribute("tabindex") ?? "none"})` });
  }
  for (const el of document.querySelectorAll("*")) {
    if (!visible(el) || tabbable(el)) continue;
    if (el.closest("button, a[href], input, select, textarea, summary") !== null) continue;
    if (typeof reactProps(el)?.onClick !== "function") continue;
    const { key, selector } = path(el);
    out.push({ key, selector, name: named(el), why: `onClick on <${el.tagName.toLowerCase()}> with no role and no tab stop` });
  }
  return out;
}

/**
 * Press Tab from the top of the page and record every stop.
 *
 * A walk that ends with tabbable elements still unvisited is a trap: focus could not leave the
 * place it was in. Two endings are not traps: visiting every stop, and a control that captures Tab
 * on purpose (the terminal) when Shift+Tab still leaves it.
 */
async function walk(page, destination, width, limit = 90) {
  await resetFocus(page);
  const stops = [];
  let ending = "limit";
  for (let index = 0; index < limit; index += 1) {
    await page.keyboard.press("Tab");
    const stop = await page.evaluate(describeFocus);
    if (!stop) {
      ending = "body";
      break;
    }
    if (stops.length > 0 && stop.key === stops[0].key) {
      ending = "wrapped";
      break;
    }
    if (stops.length > 0 && stop.key === stops[stops.length - 1].key) {
      // Tab did not move focus. The terminal is the measured legitimate case: it captures Tab as
      // input. Try the other direction before calling it a trap.
      await page.keyboard.press("Shift+Tab");
      const back = await page.evaluate(describeFocus);
      if (back && back.key !== stop.key) {
        stops.push(stop);
        ending = "captured-tab";
        note(`${destination} @${width}: ${stop.selector} captures Tab (terminal input); Shift+Tab leaves it`);
      } else {
        stops.push(stop);
        ending = "stuck";
      }
      break;
    }
    stops.push(stop);
  }
  await page.evaluate(() => document.body.removeAttribute("tabindex"));
  const snapshot = await page.evaluate(tabbableSnapshot);
  const visited = new Set(stops.map((stop) => stop.key));
  const unvisited = snapshot.filter((entry) => !visited.has(entry.key));

  const state = `${destination} @${width}`;
  if (stops.length === 0) {
    finding(state, width, "no tab stops", "P1", "(whole page)", "Tab from the page top focused nothing", "Give the page at least one focusable control");
    return;
  }
  if (!stops[0].className.includes("skip-link")) {
    finding(state, width, "skip link is not the first Tab stop", "P1", stops[0].selector, `first stop is "${stops[0].name}"`, "Render the skip link first in the document");
  }
  for (const stop of stops) {
    if (!stop.visible || !stop.onScreen) {
      // A clipped 1x1 input behind a styled label (file upload, terminal) is the accepted proxy
      // pattern WHEN the visible container shows the ring; without one it is a lost keyboard user.
      finding(
        state,
        width,
        stop.ring ? "hidden proxy control receives focus (visible ring on its container)" : "invisible element receives focus",
        stop.ring ? "P3" : "P1",
        stop.selector,
        `"${stop.name}" is focused but ${stop.visible ? "outside the viewport" : "not visible"}${stop.ring ? `; the ring is drawn on ${stop.ringOn}` : " and no ring is drawn anywhere"}`,
        stop.ring
          ? "Accepted proxy pattern; keep it out of the accessibility tree duplication and keep the container ring"
          : "Remove it from the tab order (tabindex=-1, hidden, or inert) or give the visible control the ring"
      );
    }
    if (stop.ariaHidden) {
      finding(state, width, "aria-hidden element receives focus", "P1", stop.selector, `"${stop.name}" is inside aria-hidden`, "Never focus content hidden from the accessibility tree");
    }
    if (!stop.ring) {
      finding(state, width, "no visible focus indicator", "P2", stop.selector, `"${stop.name}" focused with outline "${stop.outline}" and no shadow`, "Add a :focus-visible ring");
    }
  }
  if (ending === "wrapped" || ending === "stuck") {
    if (unvisited.length > 0) {
      finding(
        state,
        width,
        ending === "stuck" ? "keyboard trap (Tab cannot leave)" : "focus trap before the end of the document",
        "P0",
        stops[stops.length - 1].selector,
        `walk ended after ${stops.length} stops with ${unvisited.length} tabbable element(s) unvisited: ${unvisited.slice(0, 4).map((entry) => `${entry.selector} "${entry.name}"`).join(", ")}`,
        "Let Tab continue through the document; trap focus only inside a modal dialog"
      );
    }
  }
  if (process.env.KBD_DEBUG) {
    console.log(`debug ${state}: ${stops.length} stop(s), ending ${ending}, ${unvisited.length} unvisited`);
    stops.forEach((stop, index) =>
      console.log(`debug   #${String(index).padStart(2)} ${stop.inDialog ? "[dialog] " : ""}${stop.selector} "${stop.name}" ring=${stop.ring} visible=${stop.visible}/${stop.onScreen}`)
    );
  }
  const missing = await page.evaluate(missingStops);
  for (const entry of missing) {
    finding(state, width, "interactive control has no tab stop", "P1", entry.selector, `${entry.why}${entry.name ? ` ("${entry.name}")` : ""}`, "Make it a button, or give it tabindex=0 and the matching role");
  }
  return { stops, ending, unvisited, snapshot };
}

/** The skip link must be first AND go somewhere: Enter moves focus to <main>. */
async function skipLink(page, destination, width) {
  await resetFocus(page);
  await page.keyboard.press("Tab");
  const first = await page.evaluate(describeFocus);
  if (!first || !first.className.includes("skip-link")) {
    finding(`${destination} @${width}`, width, "skip link missing from the first Tab stop", "P1", first?.selector ?? "(none)", "the first Tab stop is not the skip link", "Render <a class=skip-link href=#main> first");
    return;
  }
  await page.keyboard.press("Enter");
  await page.waitForTimeout(100);
  const after = await page.evaluate(describeFocus);
  if (!after || after.selector !== "main#main" && !after.selector.startsWith("main")) {
    finding(`${destination} @${width}`, width, "skip link does not move focus", "P1", after?.selector ?? "(none)", "Enter on the skip link left focus somewhere else", "Point it at the focusable <main id=main tabindex=-1>");
  } else {
    note(`${destination} @${width}: skip link reaches ${after.selector}`);
  }
  // Put the address back so the next hash navigation is read as a change.
  await page.evaluate(() => window.history.replaceState(null, "", "#home"));
}

/** A strip of buttons: do the arrow keys, Home and End move focus? */
async function stripKeys(page, destination, width, selector, label, reportArrows = true) {
  const buttons = page.locator(selector);
  const count = await buttons.count();
  if (count === 0) {
    note(`${destination} @${width}: no ${label} strip to test`);
    return;
  }
  const first = buttons.first();
  const last = buttons.nth(count - 1);
  const read = () => page.evaluate(describeFocus);
  const keyOf = async (target) => {
    await target.focus();
    return (await read())?.key ?? null;
  };
  const firstKey = await keyOf(first);
  const lastKey = await keyOf(last);
  const press = async (key) => {
    await page.keyboard.press(key);
    return (await read())?.key ?? null;
  };
  const results = {};
  // Each key is pressed where it can move: Home from the last stop, End from the first, and the
  // arrows from the first (ArrowLeft only proves itself if it wraps to the last).
  await first.focus();
  results.ArrowRight = (await press("ArrowRight")) !== firstKey ? "moved" : "did not move";
  await first.focus();
  results.ArrowLeft = (await press("ArrowLeft")) !== firstKey ? "moved" : "did not move";
  await last.focus();
  results.Home = (await press("Home")) === firstKey ? "moved" : "did not move";
  await first.focus();
  results.End = (await press("End")) === lastKey ? "moved" : "did not move";
  note(`${destination} @${width}: ${label} arrow keys: ${Object.entries(results).map(([key, value]) => `${key} ${value}`).join(", ")}`);
  const anyMoved = Object.values(results).some((value) => value === "moved");
  if (!anyMoved && reportArrows) {
    finding(`${destination} @${width}`, width, `${label} ignores arrow keys`, "P2", selector, "ArrowRight/ArrowLeft/Home/End do not move focus", "Add roving-tabindex arrow handling (SegmentedTabs' model) or document that Tab is the only pattern");
  }
  return results;
}

/** Open a dialog, measure its focus, and close it with Escape. */
async function dialogAudit(page, destination, width, label, opener, expectedName) {
  await opener.focus();
  const openerStop = await page.evaluate(describeFocus);
  await page.keyboard.press("Enter");
  const dialog = page.locator('[role="dialog"]').last();
  try {
    await dialog.waitFor({ state: "visible", timeout: 5_000 });
  } catch {
    finding(`${destination} @${width}`, width, `${label}: dialog did not open from the keyboard`, "P0", openerStop?.selector ?? "?", "Enter on the opener opened nothing", "Make the opener a real button/summary that opens the dialog");
    return;
  }
  await settle(page, 250);
  const state = await page.evaluate(() => {
    const el = document.activeElement;
    const dialog = [...document.querySelectorAll('[role="dialog"]')].pop();
    return {
      inside: el !== null && dialog !== undefined && dialog.contains(el),
      name: (el?.getAttribute("aria-label") || el?.textContent || "").replace(/\s+/g, " ").trim().slice(0, 60),
      selector: el ? el.tagName.toLowerCase() + (typeof el.className === "string" && el.className ? `.${el.className.split(/\s+/)[0]}` : "") : "(none)",
      ariaModal: dialog?.getAttribute("aria-modal"),
      labelled: (dialog?.getAttribute("aria-label") || dialog?.getAttribute("aria-labelledby") || "") !== ""
    };
  });
  const where = `${destination} @${width}`;
  if (!state.inside) {
    finding(where, width, `${label}: focus does not enter the dialog`, "P0", state.selector, `focus is "${state.name}", outside the dialog`, "Focus the first field (or the dialog) on open");
  }
  if (state.ariaModal !== "true") {
    finding(where, width, `${label}: dialog is not aria-modal`, "P1", `[role=dialog]`, `aria-modal="${state.ariaModal}"`, "Mark the top dialog aria-modal=\"true\"");
  }
  if (!state.labelled) {
    finding(where, width, `${label}: dialog has no accessible name`, "P1", `[role=dialog]`, "no aria-label or aria-labelledby", "Label the dialog by its title");
  }
  // Tab stays inside: the loop must repeat a key before it ever lands outside the dialog.
  const seen = new Set();
  let escaped = null;
  let repeats = 0;
  for (let index = 0; index < 40; index += 1) {
    await page.keyboard.press("Tab");
    const stop = await page.evaluate(describeFocus);
    if (!stop) { escaped = "(nothing)"; break; }
    if (!stop.inDialog) { escaped = stop.selector; break; }
    if (seen.has(stop.key)) { repeats += 1; break; }
    seen.add(stop.key);
  }
  if (escaped !== null) {
    finding(where, width, `${label}: Tab leaves the dialog`, "P0", escaped, `focus escaped to ${escaped} after ${seen.size} stops`, "Trap Tab inside the top dialog");
  } else if (seen.size >= 40 && repeats === 0) {
    finding(where, width, `${label}: Tab never repeats inside the dialog`, "P2", `[role=dialog]`, "40 stops without a cycle", "Check the trap has a finite cycle");
  }
  // Shift+Tab from the first stop wraps to the last.
  await page.keyboard.press("Shift+Tab");
  const back = await page.evaluate(describeFocus);
  if (!back?.inDialog) {
    finding(where, width, `${label}: Shift+Tab leaves the dialog`, "P0", back?.selector ?? "(nothing)", "reverse tab escaped the dialog", "Wrap Shift+Tab from the first stop to the last");
  }
  // Escape closes it and focus returns to the opener.
  await page.keyboard.press("Escape");
  let closed = true;
  try {
    await dialog.waitFor({ state: "hidden", timeout: 3_000 });
  } catch {
    closed = false;
  }
  if (!closed) {
    finding(where, width, `${label}: Escape does not close the dialog`, "P1", `[role=dialog]`, "the dialog is still visible", "Close on Escape");
  }
  await page.waitForTimeout(100);
  const returned = await page.evaluate((openerKey) => {
    const at = (key) => {
      let node = document.body;
      for (const part of String(key).split(">")) {
        const match = /^(\w+):nth-child\((\d+)\)$/.exec(part);
        if (!match || !node) return null;
        node = node.children[Number(match[2]) - 1] ?? null;
      }
      return node;
    };
    const opener = at(openerKey);
    const active = document.activeElement;
    const openerVisible = opener !== null && opener.checkVisibility?.({ checkOpacity: true, checkVisibilityCSS: true }) === true;
    return {
      openerExists: opener !== null,
      openerVisible,
      same: opener !== null && opener === active,
      onBody: active === document.body,
      selector: active ? active.tagName.toLowerCase() + (typeof active.className === "string" && active.className ? `.${active.className.split(/\s+/)[0]}` : "") : "(none)"
    };
  }, openerStop?.key ?? "");
  if (!returned.same) {
    if ((returned.openerExists && returned.openerVisible) || returned.onBody) {
      finding(where, width, `${label}: focus is not returned to the opener`, "P1", returned.selector, `opener was ${openerStop?.selector}, focus is now ${returned.selector}`, "Restore focus to the element that opened the dialog");
    } else {
      note(`${destination} @${width}: ${label} opener is gone from view; focus returned to ${returned.selector}`);
    }
  }
  if (expectedName && !state.name.includes(expectedName)) {
    note(`${destination} @${width}: ${label} initial focus "${state.name}" (expected to contain "${expectedName}")`);
  }
}

/** The phone navigation drawer: focus enters, Tab stays, Escape closes, focus returns. */
async function drawerAudit(page, destination, width) {
  const toggle = page.locator(".workspace-nav-toggle");
  if ((await toggle.count()) === 0) {
    note(`${destination} @${width}: no navigation drawer at this width`);
    return;
  }
  await toggle.focus();
  await page.keyboard.press("Enter");
  const sidebar = page.locator('aside.workspace-sidebar[role="dialog"]');
  try {
    await sidebar.waitFor({ state: "visible", timeout: 5_000 });
  } catch {
    finding(`${destination} @${width}`, width, "navigation drawer does not open", "P1", ".workspace-nav-toggle", "Enter on the Navigation button opened no dialog", "Open the drawer from the keyboard");
    return;
  }
  await settle(page, 250);
  const inside = await page.evaluate(() => {
    const panel = document.querySelector('aside.workspace-sidebar[role="dialog"]');
    return panel !== null && panel.contains(document.activeElement);
  });
  if (!inside) {
    finding(`${destination} @${width}`, width, "drawer: focus does not enter", "P1", "aside.workspace-sidebar", "focus stayed outside the drawer", "Focus the current destination on open");
  }
  const seen = new Set();
  let escaped = null;
  for (let index = 0; index < 40; index += 1) {
    await page.keyboard.press("Tab");
    const inPanel = await page.evaluate(() => document.querySelector('aside.workspace-sidebar[role="dialog"]')?.contains(document.activeElement) ?? false);
    if (!inPanel) { escaped = await page.evaluate(describeFocus); break; }
    const key = escapedKey(await page.evaluate(() => document.activeElement?.outerHTML?.slice(0, 120) ?? ""));
    if (seen.has(key)) break;
    seen.add(key);
  }
  if (escaped !== null) {
    finding(`${destination} @${width}`, width, "drawer: Tab leaves the drawer", "P0", escaped?.selector ?? "(none)", `focus escaped to ${escaped?.selector}`, "Trap Tab inside the open drawer");
  }
  await page.keyboard.press("Escape");
  await sidebar.waitFor({ state: "hidden", timeout: 3_000 }).catch(() => {});
  const visible = await sidebar.isVisible().catch(() => false);
  if (visible) {
    finding(`${destination} @${width}`, width, "drawer: Escape does not close", "P1", "aside.workspace-sidebar", "drawer still visible after Escape", "Close on Escape");
  }
  await page.waitForTimeout(100);
  const returned = await page.evaluate(() => document.activeElement?.className?.toString?.() ?? "");
  if (!String(returned).includes("workspace-nav-toggle")) {
    const stop = await page.evaluate(describeFocus);
    finding(`${destination} @${width}`, width, "drawer: focus is not returned", "P2", stop?.selector ?? "(none)", "focus did not go back to the Navigation button", "Return focus to the trigger on close");
  }
}

function escapedKey(text) {
  return text;
}

// ---------------------------------------------------------------------------------------------
// States: the ten destinations, at both widths. (Transplanted onto integration/stage1, whose
// Device strip is six tabs: Overview and Memory are gone, so the walk stops naming them.)
// ---------------------------------------------------------------------------------------------

const DESTINATIONS = [
  ["Overview", "#home", "h1"],
  ["Machines", "#machines", "h1"],
  ["Activity", "#activity", "h1"],
  ["Access", "#access", "h1"],
  ["Device Terminal", "#device/terminal", "h2"],
  ["Device Screen", "#device/screen", "h2"],
  ["Device Files", "#device/files", "h2"],
  ["Device Runs", "#device/runs", "h2"],
  ["Device Tools", "#device/tools", "h2"],
  ["Device Machine", "#device/machine", "h2"]
];

async function goTo(page, hash, destination) {
  await page.evaluate((target) => {
    window.location.hash = target;
  }, hash);
  await page.waitForTimeout(600);
  // A destination that reads a device route can lag behind the hash: give its marker a moment.
  if (destination === "Device Files") await page.getByText("notes.txt").first().waitFor({ timeout: 4_000 }).catch(() => {});
  if (destination === "Device Runs") await page.locator(".runs-row").first().waitFor({ timeout: 4_000 }).catch(() => {});
  if (destination === "Device Tools") await page.locator(".tool-row").first().waitFor({ timeout: 4_000 }).catch(() => {});
  if (destination === "Device Machine") await page.locator("#system-processes").waitFor({ timeout: 4_000 }).catch(() => {});
  await page.waitForTimeout(250);
}

let server = null;
let browser = null;

try {
  const started = await startServer();
  server = started.server;
  const origin = started.origin;
  console.log(`keyboard-audit: serving dist/index.html at ${origin}/`);

  const executablePath =
    process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || process.env.CONSOLE_BROWSER || undefined;
  browser = await playwright.chromium.launch(executablePath ? { executablePath } : {});

  for (const width of [1280, 390]) {
    const context = await browser.newContext({
      viewport: { width, height: width === 390 ? 844 : 900 },
      colorScheme: "light",
      deviceScaleFactor: 1
    });
    const page = await context.newPage();
    await installPage(page, origin);
    await boot(page, origin);

    // One machine is enough for every page below.
    await page.locator("details.machine-menu > summary").click();
    await page.locator(".machine-pop").getByRole("button", { name: /^workshop/ }).first().click();
    await page.locator(".machine-summary").waitFor({ state: "visible", timeout: 5_000 }).catch(() => {});
    await settle(page, 300);

    for (const [destination, hash] of DESTINATIONS) {
      await goTo(page, hash, destination);
      await walk(page, destination, width);
    }

    await goTo(page, "#home", "Overview");
    await skipLink(page, "Overview", width);
    // Rail: only at the wide width is it a visible sidebar; the phone's rail is the drawer.
    if (width >= 1280) await stripKeys(page, "Overview", width, "nav.rail .rail-btn", "rail", false);
    await goTo(page, "#device/terminal", "Device Terminal");
    await stripKeys(page, "Device Terminal", width, "nav.device-tabs .device-tab", "device tabs");
    if (width < 640) await drawerAudit(page, "Overview", width);

    // Connect is a sheet reachable from the account menu on every page.
    await goTo(page, "#home", "Overview");
    await page.locator(".account > summary").click();
    await dialogAudit(
      page,
      "Overview",
      width,
      "Connect sheet",
      page.locator(".account-pop").getByRole("button", { name: "Connect a client", exact: true }),
      "Connect"
    );

    // Rename and Remove are the fleet row's two modal actions.
    await goTo(page, "#machines", "Machines");
    const menu = page.locator(".fleet-table .row-menu summary").first();
    await menu.click();
    await dialogAudit(page, "Overview", width, "Rename dialog", page.locator(".fleet-table .row-menu").first().getByRole("button", { name: "Rename", exact: true }));
    await page.keyboard.press("Escape").catch(() => {});
    await menu.click();
    await dialogAudit(page, "Overview", width, "Remove dialog", page.locator(".fleet-table .row-menu").first().getByRole("button", { name: "Remove", exact: true }), "Remove");

    await context.close().catch(() => {});
  }
} catch (error) {
  findings.push({
    destination: "(audit)",
    width: 0,
    issue: "audit run failed",
    severity: "P0",
    element: "",
    detail: error instanceof Error ? error.stack || error.message : String(error),
    suggestion: ""
  });
} finally {
  await browser?.close().catch(() => {});
  await stopServer(server);
}

// The issue list. One line per finding, then a count by severity.
const order = { P0: 0, P1: 1, P2: 2, P3: 3 };
findings.sort((a, b) => order[a.severity] - order[b.severity] || String(a.destination).localeCompare(String(b.destination)));
console.log("\ndestination | width | issue | severity | element | suggestion");
for (const entry of findings) {
  console.log(`${entry.destination} | ${entry.width} | ${entry.issue} | ${entry.severity} | ${entry.element} | ${entry.suggestion}`);
  if (entry.detail) console.log(`    evidence: ${entry.detail}`);
}
const counts = {};
for (const entry of findings) counts[entry.severity] = (counts[entry.severity] ?? 0) + 1;
console.log(`\nkeyboard-audit: ${findings.length} finding(s) ${JSON.stringify(counts)}`);
if (findings.some((entry) => entry.severity !== "P3")) process.exitCode = 1;
for (const text of notes) console.log(`note: ${text}`);
