// The launch, sign-in and loopback fixture the journey simulation stands on.
//
// This is a MINIMAL EXTRACTION of browser-gate.mjs, not a second gate: the Chromium discovery,
// the loopback page server, the Playwright route fixture and the sign-in path are the gate's,
// copied so the simulation measures the same page the gate does. The gate carries a whole
// product audit and its assertions; this file carries only what a journey needs to start.
//
//   node scripts/journey-sim.mjs
//
// Environment (same names as the gate):
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH  the owned Chromium to launch
//   JOURNEY_ROOT                        where the browser profile and artifacts go

import { chromium } from 'playwright';
import http from 'node:http';
import { existsSync, readdirSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
export const DIST_INDEX = path.join(WEB, 'dist', 'index.html');

// The same discovery order as the gate: an explicit override, then Playwright's answer, then the
// newest intact revision in its cache. It never installs a runtime or downloads a browser.
export function findChromium() {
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

// The gate pins its clock to noon so every local-day window sits inside one day. The simulation
// does the same, for the same reason: the fixtures below reason about "today".
export const NOW = (() => {
  const at = new Date();
  at.setHours(12, 0, 0, 0);
  return at.getTime();
})();
export const DAY_START = (() => {
  const at = new Date(NOW);
  at.setHours(0, 0, 0, 0);
  return at.getTime();
})();

// The one machine the journeys act on. Shape copied from the gate's DEVICE: the live fleet's ids
// are 64 hex, because the Connect sentence carries one in a URL.
export const DEVICE = {
  id: '4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687',
  name: 'DESKTOP-9VH92BJ',
  online: true,
  version: '0.3.42',
  last_seen_ms: NOW,
  last_frame_ms: NOW - 12_000,
  today: { client_calls: 0, failed: 0 },
  last_attempt: { attempts: 1, reason: 'the console accepted the channel and then dropped it' },
  update: {
    current: '0.3.42',
    verdict: { outcome: 'ok', detail: 'started 0.3.42' },
    last_update: { to: '0.3.43', outcome: 'refused', at_ms: NOW - 60_000 },
    last_check: { at_ms: NOW - 20 * 60_000, trigger: 'channel' }
  },
  last_outage: { away_ms: 41 * 60_000, back_at_ms: NOW - 2 * 60 * 60_000 },
  host: {
    os: { name: 'Windows', release: 'Windows 11', version: '10.0.26100', arch: 'x86_64' },
    cpu: { cores: 12, percent_used: 6 },
    sessions: [
      { id: 0, state: 'disconnected' },
      { id: 2, user: 'Administrator', state: 'disconnected' },
      { id: 5, state: 'connected' }
    ],
    helper: { registered: true, pid: 4812, session: 2 },
    restarts: [{ at_ms: NOW - 60 * 60_000, version: '0.3.42', channel: 'stable', pid: 4200 }],
    update: {
      current: { version: '0.3.42', channel: 'stable' },
      previous: null,
      pending: null,
      last_swap: null,
      repairs: []
    }
  }
};

// Two tools across two capabilities: enough for Home's counts line and the Token form's catalogue.
export const TOOL_NAMES = [
  'terminal.create',
  'terminal.list',
  'terminal.read',
  'terminal.resize',
  'terminal.write',
  'terminal.close',
  'plugins.list',
  'forward.list'
];
export const DESTRUCTIVE_TOOLS = new Set(['terminal.create', 'terminal.write']);

export const PLUGIN = {
  id: 'com.example.hello',
  namespace: 'hello',
  name: 'Hello',
  version: '0.1.0',
  description: 'Two friendly tools',
  state: 'running',
  tools: 2,
  path: 'C:\\dev\\plugins\\hello',
  last_error: null
};

export const TOKENS = [
  {
    id: 'sim-token-on-device',
    name: 'sim-laptop',
    kind: 'device',
    device_id: DEVICE.id,
    tools: ['files.read', 'terminal.read'],
    allow_destructive: false,
    created_at_ms: NOW - 2 * 60 * 60_000,
    last_used_ms: NOW - 90 * 60_000,
    expires_at_ms: NOW + 30 * 86400_000
  },
  {
    id: 'sim-token-fleet',
    name: 'sim-harness-fleet',
    kind: 'fleet',
    device_id: '',
    device_ids: [DEVICE.id],
    tools: ['files.read', 'runs.exec'],
    allow_destructive: true,
    created_at_ms: NOW - 4 * 60 * 60_000
  }
];

// The record's two audiences: one AI client call that failed, one console read, and a day of
// history. Activity draws them, Home's day line counts them.
export const AUDIT_LINE = {
  ts_ms: NOW - 5 * 60_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: 'sim-token-on-device',
  tool: 'runs.exec',
  detail: 'run r-1 exited 1 in 42 ms',
  status: 500,
  caller: 'client',
  trace: 'trace-sim-1'
};
export const CONSOLE_LINE = {
  ts_ms: NOW - 20_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: null,
  tool: 'terminal.list',
  detail: null,
  status: 200,
  caller: 'console',
  trace: 'trace-sim-2'
};
export const HISTORIC_LINES = Array.from({ length: 24 }, (_, index) => ({
  ts_ms: DAY_START + 1_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: null,
  tool: index < 3 ? `runs.${index}` : `history.${index}`,
  detail: null,
  status: index === 0 ? 502 : 200,
  caller: index < 3 ? 'client' : 'console',
  trace: `trace-hist-${index}`
}));

/**
 * The local calendar day for the lines one route serves, by the page's four buckets.
 * Copied from the gate: Activity's header must count the same day the console would.
 */
export function dayCounts(lines) {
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
  for (const line of lines) {
    if (line.tool === 'device.left' || line.tool === 'device.joined') continue;
    const failed =
      Number(line.status) >= 400 ||
      line.ok === false ||
      String(line.detail ?? '').startsWith('jsonrpc error');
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
  return day;
}

const json = (body, status = 200) => ({ status, body });
const bodyOf = (request) => {
  try {
    return request.postDataJSON() ?? {};
  } catch {
    return {};
  }
};

const workspaceFixture = () => ({
  id: 'sim-workspace-0001',
  name: 'Sim workspace',
  policy: 'strict',
  principals: 1,
  granted: [DEVICE.id]
});

/**
 * The loopback fixture: the console's HTTP routes and the MCP method answers the journeys touch.
 *
 * Every answer is derived from the mutable `state`, which a journey sets before it runs (an empty
 * token registry for the first connect, a populated one for revoke). Unhandled requests are
 * recorded, so a journey that silently depends on a route this file forgot fails loudly.
 */
export function createFixture() {
  const state = {
    signedIn: false,
    selected: true,
    tokens: [],
    createdTokens: [],
    revokedTokens: [],
    enrolls: 0,
    auditLines: [],
    echoWrites: '',
    echoed: false,
    cursor: 0,
    sessions: 0,
    streamOpened: false,
    unhandled: [],
    events: new Set(),
    /** The page's hidden work session and transaction (B2b); `sessions` stays the operator's count. */
    work: { seq: 0, sessions: new Map(), txns: new Map() }
  };

  const REQUIRED_NO_SESSION = new Set([
    'browser.close', 'browser.eval', 'browser.navigate', 'browser.open', 'browser.screenshot',
    'browser.shutdown', 'files.list', 'files.mkdir', 'files.read', 'files.write', 'host.restart',
    'memory.list', 'memory.search', 'monitor.add', 'monitor.probe', 'monitor.remove', 'plugins.add',
    'plugins.logs', 'plugins.remove', 'plugins.restart', 'runs.exec', 'screen.capture',
    'system.net_test', 'system.process_kill'
  ]);
  const SESSION_REQUIRED = (name) =>
    `${name}: session_required: this call must ride a session: create one with \`terminal.create\`, then \`txn.begin {session, purpose}\` and pass \`txn\` on calls that name no session`;

  const reset = () => {
    // `signedIn` is NOT reset: the page keeps its session and a journey never signs in again.
    state.selected = true;
    state.tokens = [];
    state.createdTokens = [];
    state.revokedTokens = [];
    state.enrolls = 0;
    state.auditLines = [CONSOLE_LINE, AUDIT_LINE, ...HISTORIC_LINES];
    state.echoWrites = '';
    state.echoed = false;
    state.cursor = 0;
    state.sessions = 0;
    state.streamOpened = false;
    state.unhandled = [];
    state.work = { seq: 0, sessions: new Map(), txns: new Map() };
  };
  reset();
  state.signedIn = false;

  const day = () => dayCounts(state.auditLines);

  function reply(request, url) {
    const method = request.method();
    const pathname = url.pathname;

    if (method === 'POST' && pathname === '/auth') {
      if (bodyOf(request).token !== 'journey-operator-token') return json({ error: 'invalid_token' }, 401);
      state.signedIn = true;
      return json({ token: 'journey-operator-token', expires_at_ms: NOW + 60 * 60 * 1000 });
    }
    if (method === 'GET' && pathname === '/session') {
      return json(
        state.signedIn
          ? { authenticated: true, email: 'operator@sim.test', via: 'token' }
          : { authenticated: false, access: { configured: false } }
      );
    }
    if (method === 'POST' && pathname === '/logout') {
      state.signedIn = false;
      return json({ access_logout: null });
    }
    if (method === 'GET' && pathname === '/health') {
      return json({ status: 'ok', devices: 1, online: 1, version: 'journey-sim' });
    }
    if (method === 'GET' && pathname === '/api/panel/bootstrap') return json({ error: 'not_found' }, 404);
    if (method === 'GET' && pathname === '/fleet') return json([DEVICE]);
    if (method === 'GET' && pathname === '/installer') return json({ available: false });
    if (method === 'GET' && /^\/fleet\/[^/]+\/connections$/.test(pathname)) return json([]);
    if (method === 'GET' && pathname === '/workspace') return json(workspaceFixture());
    if (method === 'GET' && pathname === '/tokens') return json([...state.tokens, ...state.createdTokens]);
    if (method === 'POST' && pathname === '/tokens') {
      const draft = bodyOf(request);
      const metadata = {
        id: `sim-created-${state.createdTokens.length + 1}`,
        name: String(draft.name ?? '').trim() || 'unnamed',
        kind: draft.device_ids ? 'fleet' : 'device',
        device_id: draft.device_id ?? '',
        ...(draft.device_ids ? { device_ids: draft.device_ids } : {}),
        tools: Array.isArray(draft.tools) ? draft.tools : TOOL_NAMES,
        allow_destructive: draft.allow_destructive === true,
        created_at_ms: NOW
      };
      const created = { ...metadata, token: `srm_sim_ui_fixture_${state.createdTokens.length + 1}_never_live` };
      state.createdTokens.push(metadata);
      return json(created);
    }
    if (method === 'DELETE' && /^\/tokens\/[^/]+$/.test(pathname)) {
      const id = decodeURIComponent(pathname.split('/')[2]);
      state.revokedTokens.push(id);
      state.tokens = state.tokens.filter((entry) => entry.id !== id);
      state.createdTokens = state.createdTokens.filter((entry) => entry.id !== id);
      return json({});
    }
    if (method === 'GET' && pathname === '/audit') {
      const device = url.searchParams.get('device');
      const lines = state.auditLines.filter((line) => device === null || line.device_id === device);
      return json([...lines].sort((left, right) => right.ts_ms - left.ts_ms));
    }
    if (method === 'GET' && pathname === '/audit/day') {
      return json({ ...day(), day_start_ms: DAY_START });
    }
    if (method === 'GET' && pathname === '/audit/source') {
      return json({
        file: 'audit.jsonl', bytes: 4096, oldest_ts_ms: DAY_START + 1_000, newest_ts_ms: NOW,
        max_bytes: 8_388_608, rotations: 0
      });
    }
    if (method === 'GET' && pathname === '/audit/join') {
      return json({
        device: url.searchParams.get('device') ?? '', asked: 0, joined: [], missing: [],
        unknown: true, journal: false, bounded: false, oldest_seq: 0, last_seq: 0, read_at_ms: NOW
      });
    }
    if (method === 'GET' && pathname === '/journal/read') {
      return json({
        device: url.searchParams.get('device'), journal: false, oldest_seq: 0, last_seq: 0,
        rows: [], more: false, read_at_ms: NOW, unknown: false
      });
    }
    if (method === 'GET' && pathname === '/journal/day') {
      return json({
        device: url.searchParams.get('device'), journal: false, day_start_ms: DAY_START,
        day_end_ms: DAY_START + 86_400_000, oldest_seq: 0, last_seq: 0, scanned: 0, more: false,
        calls: {
          console: { calls: 0, failed: 0 }, panel: { calls: 0, failed: 0 }, mesh: { calls: 0, failed: 0 },
          loopback: { calls: 0, failed: 0 }, unknown: { calls: 0, failed: 0 }
        },
        read_at_ms: NOW, unknown: false
      });
    }
    if (method === 'GET' && pathname === '/denials') return json([]);
    // The console's static registry: the page's one catalogue (D1/O21), descriptions and flags
    // included. `/fleet/:id/tools` is retired; an unexpected request lands in state.unhandled.
    if (method === 'GET' && pathname === '/tools') {
      return json(
        TOOL_NAMES.map((name) => ({
          name,
          description: `${name} on the simulated machine`,
          destructive: DESTRUCTIVE_TOOLS.has(name)
        }))
      );
    }
    if (method === 'POST' && pathname === '/enroll') {
      state.enrolls += 1;
      return json({ code: 'sim-enroll-code-0001', expires_at_ms: NOW + 15 * 60_000 });
    }
    if (method === 'POST' && pathname === '/mcp') {
      const call = bodyOf(request)?.request?.params;
      const name = call?.name;
      const args = call?.arguments ?? {};
      const text = (value) => json({ result: { content: [{ type: 'text', text: JSON.stringify(value) }] } });
      if (REQUIRED_NO_SESSION.has(name) && !state.work.txns.has(String(args.txn ?? ''))) {
        return json({ result: { isError: true, content: [{ type: 'text', text: SESSION_REQUIRED(name) }] } });
      }
      if (name === 'terminal.create') {
        if (typeof args.goal === 'string' && args.goal.length > 0) {
          state.work.seq += 1;
          const id = `sim-work-${state.work.seq}`;
          state.work.sessions.set(id, { txn: null, goal: args.goal });
          return text({ id });
        }
        state.sessions += 1;
        return text({ id: `sim-pty-${state.sessions}` });
      }
      if (name === 'txn.begin') {
        const session = String(args.session ?? '');
        const hidden = state.work.sessions.get(session);
        if (hidden) {
          if (hidden.txn) {
            return json({
              result: {
                isError: true,
                content: [{ type: 'text', text: 'txn.begin: txn_already_open: a transaction is already open for that scope; commit or abort it first' }],
                structuredContent: { txn: hidden.txn, purpose: args.purpose }
              }
            });
          }
          const txn = `sim-work-txn-${session.slice('sim-work-'.length)}`;
          hidden.txn = txn;
          state.work.txns.set(txn, session);
          return text({ txn, started_at_ms: NOW, goal_at_start: null });
        }
        return text({ txn: `sim-txn-${state.sessions}`, started_at_ms: NOW, goal_at_start: null });
      }
      if (name === 'terminal.list') {
        return text([...state.work.sessions].map(([id, entry]) => ({
          id,
          kind: 'pty',
          started_at_ms: NOW,
          holder: { kind: 'mesh', token_id: null },
          goal: { text: entry.goal, by: { kind: 'mesh', token_id: null }, at_ms: NOW }
        })));
      }
      if (name === 'terminal.write') {
        state.echoWrites += String(args.data ?? '');
        if (state.echoWrites.includes('\n') || state.echoWrites.includes('\r')) state.echoed = true;
        return text({});
      }
      if (name === 'terminal.read') {
        if (state.echoed && state.cursor === 0) {
          const data = `$ ${state.echoWrites.trim()}\r\nhello from the simulated shell\r\n`;
          state.cursor = Buffer.byteLength(data);
          return text({ data, cursor: state.cursor });
        }
        return text({ data: '', cursor: state.cursor });
      }
      if (name === 'terminal.resize') return text({ rows: 24, cols: 80 });
      if (name === 'terminal.close') {
        const id = String(args.id ?? '');
        const hidden = state.work.sessions.get(id);
        if (hidden) {
          state.work.sessions.delete(id);
          if (hidden.txn) state.work.txns.delete(hidden.txn);
          return text({ closed: true, txn_aborted: hidden.txn });
        }
        return text({});
      }
      if (name === 'txn.commit' || name === 'txn.abort') {
        const txn = String(args.txn ?? '');
        state.work.txns.delete(txn);
        for (const entry of state.work.sessions.values()) if (entry.txn === txn) entry.txn = null;
        return text({ txn, state: name === 'txn.commit' ? 'committed' : 'aborted' });
      }
      if (name === 'plugins.list') return text([PLUGIN]);
      if (name === 'memory.list' || name === 'memory.search') return text({ ok: true, results: [] });
      if (name === 'monitor.list') return text({ ok: true, interval_secs: 15, targets: [] });
      if (name === 'forward.list') return text([]);
      if (name === 'runs.list') return text([]);
      state.unhandled.push(`MCP ${name}`);
      return json({ error: { code: -32601, message: `journey-sim has no ${name}` } }, 200);
    }
    state.unhandled.push(`${method} ${pathname}`);
    return json({ error: 'not_found' }, 404);
  }

  return { state, reply, reset };
}

/**
 * Start the loopback page server: the built page, the two streams, and the honest 404 for the
 * entry identity read. Everything else is the Playwright fixture's.
 */
export async function startServer({ indexHtml, state, streamRoute }) {
  // The page's favicon links are real requests; the gate serves the same files the console does
  // so a request the browser makes is never an unhandled 404. The map is the gate's own.
  const iconFiles = {
    '/favicon.ico': 'icon.png',
    '/assets/icon.png': 'icon.png',
    '/assets/icon-16.png': 'icon-16.png',
    '/assets/icon-32.png': 'icon-32.png'
  };
  const icons = new Map(await Promise.all(Object.entries(iconFiles).map(async ([urlPath, file]) => [
    urlPath,
    await readFile(path.resolve(WEB, '../assets', file))
  ])));
  const server = http.createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1');
    if (request.method === 'GET' && (url.pathname === '/' || url.pathname === '/index.html')) {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
      response.end(indexHtml);
      return;
    }
    if (request.method === 'GET' && icons.has(url.pathname)) {
      response.writeHead(200, { 'content-type': 'image/png', 'cache-control': 'no-store' });
      response.end(icons.get(url.pathname));
      return;
    }
    // The page's boot read of the entry identity is a real HTTP request; the console has no
    // /entry/* route, so 404 is its honest answer (the gate's own comment, P0 2.0.50).
    if (request.method === 'GET' && url.pathname === '/entry/identity') {
      response.writeHead(404, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
      response.end(JSON.stringify({ error: 'not_found' }));
      return;
    }
    if (request.method === 'GET' && streamRoute.test(url.pathname)) {
      state.streamOpened = true;
      response.writeHead(200, {
        'content-type': 'text/event-stream; charset=utf-8',
        'cache-control': 'no-store',
        'x-accel-buffering': 'no'
      });
      response.write(': stream open\n\n');
      let sent = 0;
      const timer = setInterval(() => {
        if (state.echoed && sent === 0) {
          sent = 1;
          const data = `$ ${state.echoWrites.trim()}\r\nhello from the simulated shell\r\n`;
          response.write(`event: output\ndata: ${JSON.stringify({ data, cursor: Buffer.byteLength(data) })}\n\n`);
          return;
        }
        response.write(': ping\n\n');
      }, 50);
      request.on('close', () => clearInterval(timer));
      return;
    }
    if (request.method === 'GET' && url.pathname === '/events') {
      response.writeHead(200, {
        'content-type': 'text/event-stream; charset=utf-8',
        'cache-control': 'no-store',
        'x-accel-buffering': 'no'
      });
      response.write(`event: snapshot\ndata: ${JSON.stringify({ lines: [], running: [] })}\n\n`);
      state.events.add(response);
      const timer = setInterval(() => response.write(': ping\n\n'), 25_000);
      request.on('close', () => {
        state.events.delete(response);
        clearInterval(timer);
      });
      return;
    }
    response.writeHead(404, { 'content-type': 'text/plain' });
    response.end('not found');
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return { server, base: `http://127.0.0.1:${server.address().port}` };
}

/** Install the fixture as the page's network, exactly as the gate does. */
export async function installRoutes(page, base, reply) {
  await page.route('**/*', async (route) => {
    const url = new URL(route.request().url());
    if (url.origin !== base) return route.continue();
    if (url.pathname === '/' || url.pathname === '/index.html') return route.continue();
    // The favicon and tab icons are the server's static files, as in the gate (its ICONS map).
    if (url.pathname === '/favicon.ico' || url.pathname.startsWith('/assets/icon')) return route.continue();
    if (url.pathname === '/entry/identity') return route.continue();
    if (url.pathname === '/events') return route.continue();
    if (/^\/terminal\/[^/]+\/[^/]+\/stream$/.test(url.pathname)) return route.continue();
    const answer = reply(route.request(), url);
    const headers = { 'cache-control': 'no-store' };
    if (answer.status === 204) return route.fulfill({ status: 204, headers });
    return route.fulfill({
      status: answer.status,
      headers: { ...headers, 'content-type': 'application/json; charset=utf-8' },
      body: JSON.stringify(answer.body)
    });
  });
}

/**
 * Launch the persistent context and return { context, page, errors }.
 *
 * The same flags as the gate: headless, light, no forced colours, a 1280x900 viewport, and
 * Chrome's own /dev/shm default kept (the host is loaded and the disk is the bottleneck).
 * Clipboard permissions are granted because the connect and enroll journeys press Copy.
 */
export async function launch({ outDir, executablePath }) {
  const profile = path.join(outDir, 'profile');
  await mkdir(profile, { recursive: true });
  const context = await chromium.launchPersistentContext(profile, {
    executablePath,
    headless: true,
    colorScheme: 'light',
    forcedColors: 'none',
    reducedMotion: 'no-preference',
    viewport: { width: 1280, height: 900 },
    ignoreDefaultArgs: ['--disable-dev-shm-usage'],
    permissions: ['clipboard-read', 'clipboard-write'],
    timeout: 600_000
  });
  const page = context.pages()[0];
  await page.clock.setFixedTime(NOW);
  const errors = [];
  page.on('console', (message) => {
    if (message.type() !== 'error') return;
    // The boot-time /entry/identity read and the device-local bootstrap probe are answered 404
    // by this loopback console, which is honest; excused by URL so no other 404 slips through.
    if (message.text().includes('404') && ['/entry/identity', '/api/panel/bootstrap']
      .some((entry) => (message.location()?.url ?? '').includes(entry))) return;
    errors.push(message.text());
  });
  page.on('pageerror', (error) => errors.push('pageerror: ' + error.message));
  page.on('response', (response) => {
    if (response.status() < 400) return;
    // The same two honest 404s the console handler excuses: this loopback console has no
    // /entry/* route and no device-local bootstrap, and the page reads exactly that.
    const pathname = new URL(response.url()).pathname;
    if (response.status() === 404 && ['/entry/identity', '/api/panel/bootstrap'].includes(pathname)) return;
    errors.push(`HTTP ${response.status()} ${response.url()}`);
  });
  return { context, page, errors };
}

/** The gate's sign-in path, reduced to the one successful attempt. */
export async function signIn(page, base) {
  await page.goto(base + '/', { waitUntil: 'domcontentloaded' });
  await page.getByRole('heading', { name: 'Sign in to the console' }).waitFor({ timeout: 15_000 });
  await page.getByLabel('Operator token').fill('journey-operator-token');
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: 15_000 });
}

export async function writeJson(file, value) {
  await mkdir(path.dirname(file), { recursive: true });
  await writeFile(file, JSON.stringify(value, null, 2) + '\n');
}

export async function readIndex() {
  return readFile(DIST_INDEX, 'utf8');
}
