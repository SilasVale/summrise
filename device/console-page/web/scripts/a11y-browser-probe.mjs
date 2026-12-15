#!/usr/bin/env node
// The accessibility fixes measured in the browser the page actually draws in.
//
//   node scripts/a11y-browser-probe.mjs
//
// `a11y-guards.test.ts` and the other jsdom tests prove the tree; they cannot prove what a
// screen reader would receive from a real xterm, nor what the accessibility layer costs a
// frame. This probe serves the built page against a stubbed console, opens a terminal in real
// Chromium, and measures:
//
//   1. the screen-reader layer: xterm's live region and row tree, the marker typed into the
//      shell coming back through the stream, and the term-host naming itself as a group
//      without a second role="log"/aria-live around xterm's own;
//   2. the frame cost of `screenReaderMode`: the same 2000-line burst rendered with the option
//      on and off (same bundle, one constructor flag flipped in the served HTML), timing
//      long tasks and frame gaps to quiescence;
//   3. dialog focus management in the Ops artifact sheet: focus lands on Close, Tab wraps,
//      Escape closes, and focus returns to the trigger;
//   4. the focus ring on the five focusable scroll regions, read as computed style after a
//      real Tab keypress;
//   5. aria-current: at most one per navigation landmark while the phone drawer is open.
//
// Exit 0 only when every measured check passes. The JSON report and a log are written under
// /mnt/build by default (A11Y_BROWSER_JSON / A11Y_BROWSER_LOG override), as the lane asked.
//
// Environment: PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH (the owned Chromium), A11Y_BROWSER_JSON,
// A11Y_BROWSER_LOG. The page is `dist/index.html`: build it first with `npm run build`.

import { chromium } from 'playwright';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const DIST_INDEX = path.join(WEB, 'dist', 'index.html');
const OUT_JSON = process.env.A11Y_BROWSER_JSON ?? '/mnt/build/page-redesign/a11y-browser.json';
const OUT_LOG = process.env.A11Y_BROWSER_LOG ?? '/mnt/build/a11y-browser.log';

const logLines = [];
function log(message) {
  logLines.push(message);
  console.log(message);
}

// ---------------------------------------------------------------------------------------------
// The browser: the owned Chromium, never an install.
// ---------------------------------------------------------------------------------------------
const EXECUTABLE =
  process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ??
  chromium.executablePath();
if (!existsSync(EXECUTABLE)) {
  throw new Error(`a11y-browser-probe: no Chromium at ${EXECUTABLE}; set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`);
}

const html = await readFile(DIST_INDEX).catch((error) => {
  console.error(`a11y-browser-probe: cannot read ${DIST_INDEX}: ${error.message}`);
  console.error('a11y-browser-probe: build the page first: cd device/console-page/web && npm run build');
  process.exit(2);
});
const htmlSha = createHash('sha256').update(html).digest('hex');

// The one flag under measurement. The built bundle carries the terminal's constructor options
// verbatim (`cursorBlink:!0,screenReaderMode:!0,scrollback:2e4`), so the off variant is the same
// page with that one boolean flipped: no rebuild, no second source tree to drift.
const SR_ON = 'cursorBlink:!0,screenReaderMode:!0,scrollback:2e4';
const SR_OFF = 'cursorBlink:!0,screenReaderMode:!1,scrollback:2e4';
const htmlOff = html.toString().replace(SR_ON, SR_OFF);
if (htmlOff === html.toString()) {
  throw new Error('a11y-browser-probe: screenReaderMode constructor flag not found in dist/index.html; the bundle changed shape');
}
// The Ops workspace mounts only on the literal `local` flag (opsFlag.ts); the built page carries
// the console's placeholder, so the probe serves it the value a console configured for Ops would.
const htmlOps = html.toString().replace('content="__OPS_STREAM__"', 'content="local"');
if (htmlOps === html.toString()) {
  throw new Error('a11y-browser-probe: ops-stream meta placeholder not found in dist/index.html');
}

let servedHtml = html.toString();
const served = () => servedHtml;

const NOW = Date.now();
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const GIB = 1024 ** 3;
const hexId = (label) => createHash('sha256').update(`summrise-a11y-probe:${label}`).digest('hex');
const DEVICE = { workshop: hexId('device/workshop'), attic: hexId('device/attic') };
const TOKEN = { workshop: hexId('token/workshop') };
const TOOL_NAMES = [
  'files.read', 'files.list', 'terminal.create', 'terminal.write', 'terminal.read',
  'terminal.resize', 'terminal.close', 'terminal.list', 'terminal.screen', 'runs.list',
  'runs.get', 'plugins.list'
];
const DESTRUCTIVE = new Set(['terminal.create', 'terminal.write']);

const DEVICES = [
  {
    id: DEVICE.workshop, name: 'workshop', online: true, version: '0.3.42',
    last_seen_ms: NOW - 12_000, last_frame_ms: NOW - 12_000, registered_at_ms: NOW - 41 * 24 * HOUR,
    today: { client_calls: 283, failed: 38 }, last_attempt: null,
    update: { current: '0.3.42', verdict: { outcome: 'ok', detail: 'started 0.3.42' }, last_update: null },
    host: {
      os: { name: 'Windows 11 Pro', version: '10.0.26100', arch: 'x86_64' },
      machine: 'DESKTOP-WORKSHOP', uptime_s: 3 * 86_400, cpu: { cores: 16 },
      memory: { total_bytes: 64 * GIB, available_bytes: 27 * GIB },
      disks: [{ name: 'C:', total_bytes: 1024 * GIB, free_bytes: 312 * GIB }],
      sessions: [{ id: 2, user: 'operator', state: 'active' }],
      helper: { registered: true, pid: 4812, session: 2 }, restarts: [], update: null
    }
  },
  {
    id: DEVICE.attic, name: 'attic', online: true, version: '0.3.42',
    last_seen_ms: NOW - 38_000, last_frame_ms: NOW - 38_000, registered_at_ms: NOW - 12 * 24 * HOUR,
    today: { client_calls: 11, failed: 0 }, last_attempt: null,
    host: {
      os: { name: 'Ubuntu', version: '24.04.1 LTS', arch: 'x86_64' }, machine: 'attic',
      uptime_s: 11 * 86_400, cpu: { cores: 8 }, memory: { total_bytes: 16 * GIB, available_bytes: 9 * GIB },
      disks: [{ name: '/', total_bytes: 512 * GIB, free_bytes: 241 * GIB }],
      sessions: [], helper: { registered: false, pid: null, session: null }, update: null
    }
  }
];
const PLUGINS = [
  { id: 'com.example.hello', namespace: 'hello', name: 'Hello', version: '0.1.0',
    description: 'Two friendly tools, and the reference for writing a plugin.',
    path: 'C:\\Users\\operator\\.summrise\\plugins\\hello', tools: 2, state: 'running', error: null }
];
const TOKENS = [
  { id: TOKEN.workshop, name: 'workshop', scopes: ['device'], device_id: DEVICE.workshop,
    created_at_ms: NOW - 3 * 86_400, last_used_ms: NOW - HOUR }
];
const SESSION = { authenticated: true, email: 'operator@summrise.test', via: 'token' };
const HEALTH = { version: '0.3.218', devices: DEVICES.length };
const MESH = { configured: true, broker: 'https://mesh.summrise.test' };
const CONNECTIONS = { [DEVICE.workshop]: [], [DEVICE.attic]: [] };
const iconPng = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
  'base64'
);

function auditLine(agoMs, overrides) {
  return {
    ts_ms: NOW - agoMs, kind: 'mcp', status: 200, device_id: DEVICE.workshop,
    sentence: 'Used a tool', caller: 'client', ...overrides
  };
}
const AUDIT = [
  auditLine(30_000, { tool: 'terminal.list', sentence: 'Listed the terminal sessions', caller: 'console' }),
  auditLine(40_000, { tool: 'runs.exec', detail: 'run r-1 exited 0 in 42 ms', sentence: 'Ran `echo hello`',
    live: true, evidence: { command: 'echo', args: ['hello'], cwd: '.', output: 'hello\n' } }),
  auditLine(2 * MINUTE, { tool: 'terminal.write', sentence: 'Typed into a terminal', live: true,
    evidence: { session: 'pty-1', input: 'dir\n' } }),
  auditLine(5 * MINUTE, { tool: 'files.list', detail: 'error', sentence: 'Listed a folder', evidence: { path: '' } }),
  auditLine(8 * MINUTE, { tool: 'memory.search', detail: 'jsonrpc error -32002', sentence: 'Searched its memory',
    evidence: { query: 'deploy', output: 'no memory matches' } })
];

// Ops workspace fixtures: one of every shape the probe needs, in the wire's own field names.
function opsEvent(card, overrides = {}) {
  const index = ['frame', 'agent_step', 'terminal', 'diff'].indexOf(card);
  return {
    id: `e-${card}`, run: 'run-4c1e', txn: 'txn-91', call: `call-${index}`, session: 'session-7f3a',
    step: index + 1, seq: index + 1, ui_card: card, lifecycle: 'recorded', status: 'ok',
    at_ms: NOW - (index + 1) * 2000, time: `16:0${index}:11`, duration_ms: 12 + index,
    actor: 'client', args_summary: `redacted ${card} arguments`, result_summary: `redacted ${card} result`,
    frame: { kind: 'viewport', id: `frame${index}`, seq: index, ts_ms: NOW - 5000 },
    links: { evidence: `/audit/${card}` }, ...overrides
  };
}
const OPS_EVENTS = [
  opsEvent('frame', { id: 'e-frame-1', step_label: 'repair CI', goal_ref: 'goal-1', plan_ref: 'plan item 3' }),
  opsEvent('agent_step', { id: 'e-step-1', step_label: 'repair CI', goal_ref: 'goal-1' }),
  opsEvent('terminal', { id: 'e-term-1', session_id: 'pty-1', command: 'npm test', output_summary: 'ok' }),
  opsEvent('diff', { id: 'e-diff-1', path: 'src/a.rs', added: 3, removed: 1, hunks: 1, target: 'src/a.rs', verb: 'write' })
];
const OPS_COUNTS = { sessions: 1, txns: 1, calls: 4, steps: 4 };
const OPS_HEALTH = { mode: 'local', state: 'ok', frames: { configured: false, target: null } };

// ---------------------------------------------------------------------------------------------
// The loopback console. The document and the two streams are real HTTP (a Playwright stub is one
// complete body, and a stream that ends immediately is exactly the failure this probe must not
// disguise); every JSON route is stubbed in installPage.
// ---------------------------------------------------------------------------------------------
const streamRoute = /^\/terminal\/[^/]+\/[^/]+\/stream$/;

/** The live terminal streams: session id -> Set<ServerResponse>. */
const streams = new Map();
/** The open activity streams, so a terminal write can publish its activity line. */
const eventStreams = new Set();
/** What the fixture shell has seen and said. */
const shell = {
  sessions: new Map(),
  echoes: new Map(),
  cursor: new Map(),
  writes: [],
  benchmarkLines: 0
};
// One shell is already running on the fixture machine, so the Terminal workspace attaches to
// what exists instead of the probe clicking "New session" first.
shell.sessions.set('pty-0', { id: 'pty-0', kind: 'pty', started_at_ms: NOW - 4 * MINUTE });

function sseWrite(response, event, data) {
  response.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
}

async function startServer() {
  const server = http.createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1');
    if (request.method === 'GET' &&
        (url.pathname === '/' || url.pathname === '/index.html' ||
         url.pathname === '/console-app' || url.pathname === '/console-app/')) {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
      response.end(served());
      return;
    }
    if (request.method === 'GET' && (url.pathname === '/assets/icon.png' || url.pathname === '/favicon.ico')) {
      response.writeHead(200, { 'content-type': 'image/png', 'cache-control': 'no-store' });
      response.end(iconPng);
      return;
    }
    if (request.method === 'GET' && url.pathname === '/events') {
      response.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-store' });
      response.write(': events open\n\n');
      eventStreams.add(response);
      const timer = setInterval(() => response.write(': ping\n\n'), 25_000);
      request.on('close', () => { eventStreams.delete(response); clearInterval(timer); });
      return;
    }
    if (request.method === 'GET' && streamRoute.test(url.pathname)) {
      const session = decodeURIComponent(url.pathname.split('/')[3]);
      response.writeHead(200, {
        'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-store', 'x-accel-buffering': 'no'
      });
      response.write(': stream open\n\n');
      const set = streams.get(session) ?? new Set();
      set.add(response);
      streams.set(session, set);
      const cursor = shell.cursor.get(session) ?? 0;
      // Replay what the fixture already holds at this cursor, the way a device's ring would.
      const held = shell.echoes.get(session) ?? '';
      if (held.length > cursor) {
        response.write(`event: output\ndata: ${JSON.stringify({ data: held.slice(cursor), cursor: held.length })}\n\n`);
      }
      const timer = setInterval(() => response.write(': ping\n\n'), 25_000);
      request.on('close', () => { set.delete(response); clearInterval(timer); });
      return;
    }
    // The benchmark door: the probe asks for a fixed burst of output, the shell streams it to
    // every attached terminal exactly as a device would.
    if (request.method === 'GET' && url.pathname === '/__bench') {
      const lines = Math.max(1, Math.min(20_000, Number(url.searchParams.get('lines') ?? '2000')));
      const tag = url.searchParams.get('tag') ?? 'bench';
      const text = Array.from({ length: lines }, (_, i) =>
        `${tag} ${String(i).padStart(5, '0')} the quick brown fox jumps over the lazy dog 0123456789`
      ).join('\r\n') + '\r\n';
      shell.benchmarkLines += lines;
      for (const [session, set] of streams) {
        const before = shell.cursor.get(session) ?? 0;
        const after = before + text.length;
        shell.cursor.set(session, after);
        shell.echoes.set(session, (shell.echoes.get(session) ?? '') + text);
        for (const stream of set) {
          stream.write(`event: output\ndata: ${JSON.stringify({ data: text, cursor: after })}\n\n`);
        }
      }
      response.writeHead(200, { 'content-type': 'application/json' });
      response.end(JSON.stringify({ lines, bytes: text.length }));
      return;
    }
    response.writeHead(404, { 'content-type': 'text/plain' });
    response.end('not found');
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => { server.off('error', reject); resolve(); });
  });
  const address = server.address();
  return { server, origin: `http://127.0.0.1:${address.port}` };
}

const json = (body, status = 200) => ({ status, body });
const bodyOf = (request) => {
  try { return request.postDataJSON() ?? {}; } catch { return {}; }
};
const textResult = (value) => ({ result: { content: [{ type: 'text', text: JSON.stringify(value) }] } });

function replyFor(request, url) {
  const method = request.method();
  const pathname = url.pathname;

  if (method === 'GET' && pathname === '/session') return json(SESSION);
  // The device-local door: a page served at /console-app asks for a panel ticket and redeems it.
  // It is answered here only so the Files page's diff pane can exist; nothing else uses it.
  if (method === 'GET' && pathname === '/api/panel/bootstrap')
    return json({ local: true, ticket: 'probe-ticket' });
  if (method === 'POST' && pathname === '/api/panel/bootstrap/redeem')
    return json({ local: true, panel_token: 'probe-panel-token' });
  if (method === 'GET' && pathname === '/api/panel/files/diff')
    return json({
      schema_version: 1,
      path: url.searchParams.get('path') ?? '',
      session: url.searchParams.get('session') ?? 'machine',
      baseline: 'available',
      new_file: false,
      truncated: false,
      lines: [
        { kind: 'context', text: 'fn main() {' },
        { kind: 'removed', text: '    old();' },
        { kind: 'added', text: '    new();' },
        { kind: 'context', text: '}' }
      ]
    });
  if (method === 'GET' && pathname === '/health') return json(HEALTH);
  if (method === 'GET' && pathname === '/fleet') return json(DEVICES);
  if (method === 'GET' && pathname === '/installer') return json({ available: false });
  if (method === 'GET' && pathname === '/tools')
    return json(TOOL_NAMES.map((name) => ({ name, destructive: DESTRUCTIVE.has(name) })));
  if (method === 'GET' && pathname === '/mesh') return json(MESH);
  if (method === 'GET' && pathname === '/tokens') return json(TOKENS);
  if (method === 'GET' && pathname === '/denials') return json([]);
  if (method === 'GET' && pathname === '/audit') return json(AUDIT);
  if (method === 'GET' && pathname === '/audit/source')
    return json({ file: 'audit.jsonl', bytes: 8_808_038, oldest_ts_ms: NOW - 3 * 24 * HOUR, newest_ts_ms: NOW,
      max_bytes: 8 * 1024 * 1024, rotations: 1, rotated: { file: 'audit.1.jsonl', oldest_ts_ms: NOW - 5 * 24 * HOUR } });
  if (method === 'GET' && pathname === '/audit/day')
    return json({ client_calls: 5, failed: 1, console: 1, console_failed: 0, poll: 0, poll_failed: 0,
      unattributed: 0, unattributed_failed: 0 });

  const fleet = /^\/fleet\/([^/]+)(?:\/(name|connections|mesh|tools))?$/.exec(pathname);
  if (fleet) {
    const deviceId = decodeURIComponent(fleet[1]);
    const leaf = fleet[2];
    if (leaf === 'tools' && method === 'GET')
      return json({ tools: TOOL_NAMES.map((name) => ({ name, description: `${name} on this machine`,
        inputSchema: { type: 'object', properties: {}, additionalProperties: false }, source: 'builtin',
        capability: name.split('.')[0], destructive: DESTRUCTIVE.has(name) })) });
    if (leaf === 'connections' && method === 'GET') return json(CONNECTIONS[deviceId] ?? []);
    if (leaf === 'name' && method === 'POST') return json({ id: deviceId, name: bodyOf(request).name ?? null });
    if (leaf === 'mesh' && method === 'GET') return json({ configured: true, reachable: true, candidates: 2 });
  }

  // The Ops workspace's two reads. Capability headers are the page's business, not the fixture's.
  if (method === 'GET' && pathname === '/ops/health') return json(OPS_HEALTH);
  if (method === 'GET' && pathname === '/ops/query') {
    return json({ events: OPS_EVENTS, frames: [], next: null, more: false, counts: OPS_COUNTS,
      source_states: { device: 'up', relay: 'down', journal: 'up' }, gaps: [], viewer: 'operator@summrise.test' });
  }

  if (method === 'POST' && pathname === '/mcp') {
    const call = bodyOf(request)?.request?.params;
    const name = call?.name;
    const args = call?.arguments ?? {};
    if (name === 'terminal.list') {
      const sessions = shell.sessions.size
        ? [...shell.sessions.values()]
        : [];
      return json(textResult(sessions));
    }
    if (name === 'terminal.screen') {
      const lines = (shell.echoes.get(String(args.id)) ?? '').split('\r\n').filter(Boolean).slice(-8);
      return json(textResult({ lines }));
    }
    if (name === 'terminal.create') {
      const id = `pty-${shell.sessions.size + 1}`;
      shell.sessions.set(id, { id, kind: 'pty', started_at_ms: Date.now() });
      return json(textResult({ id }));
    }
    if (name === 'terminal.resize') return json(textResult({ rows: 24, cols: 80 }));
    if (name === 'terminal.write') {
      const data = String(args.data ?? '');
      shell.writes.push(data);
      const session = String(args.id ?? '');
      const line = data.replace(/\r/g, '');
      if (line) {
        const held = shell.echoes.get(session) ?? '';
        const cursor = held.length;
        shell.echoes.set(session, held + line);
        shell.cursor.set(session, cursor + line.length);
      }
      for (const stream of streams.get(session) ?? []) {
        sseWrite(stream, 'output', { data: line, cursor: shell.cursor.get(session) ?? 0 });
      }
      return json(textResult({}));
    }
    if (name === 'terminal.read') return json(textResult({ data: '', cursor: shell.cursor.get(String(args.id)) ?? 0 }));
    if (name === 'terminal.close') { shell.sessions.delete(String(args.id)); return json(textResult({})); }
    if (name === 'runs.list') {
      return json(textResult([
        { id: 'r-1', command: 'echo', args: ['hello'], cwd: '.', exit_code: 0, timed_out: false,
          duration_ms: 42, started_at_ms: NOW - 5 * MINUTE, stdout_bytes: 6, stderr_bytes: 0 },
        { id: 'r-2', command: 'npm test', args: [], cwd: '.', exit_code: 1, timed_out: false,
          duration_ms: 9_500, started_at_ms: NOW - 9 * MINUTE, stdout_bytes: 1200, stderr_bytes: 34 }
      ]));
    }
    if (name === 'runs.get') {
      return json(textResult({ id: String(args.id), command: 'echo', args: ['hello'], cwd: '.', exit_code: 0,
        timed_out: false, duration_ms: 42, started_at_ms: NOW - 5 * MINUTE, stdout: 'hello\n', stderr: '' }));
    }
    if (name === 'files.list') {
      return json(textResult([{ name: 'docs', kind: 'directory', len: 0 },
        { name: 'notes.txt', kind: 'file', len: 12 }]));
    }
    if (name === 'files.read')
      return json(textResult('fn main() {\n    new();\n}\n'));
    if (name === 'plugins.list') return json(textResult(PLUGINS));
    if (name === 'monitor.list') return json(textResult({ ok: true, interval_secs: 15, targets: [] }));
    return null;
  }
  return null;
}

async function installPage(page, origin) {
  await page.route('**/*', async (route) => {
    const request = route.request();
    let url;
    try { url = new URL(request.url()); } catch { await route.abort('blockedbyclient').catch(() => {}); return; }
    if (url.origin !== origin) { await route.abort('blockedbyclient').catch(() => {}); return; }
    if (url.pathname === '/' || url.pathname === '/index.html' ||
        url.pathname === '/console-app' || url.pathname === '/console-app/' ||
        url.pathname === '/assets/icon.png' || url.pathname === '/favicon.ico') {
      await route.continue();
      return;
    }
    if (url.pathname === '/events' || streamRoute.test(url.pathname)) { await route.continue(); return; }
    const reply = replyFor(request, url);
    if (reply) {
      const headers = { 'cache-control': 'no-store' };
      if (reply.status === 204) { await route.fulfill({ status: 204, headers }); return; }
      await route.fulfill({ status: reply.status,
        headers: { ...headers, 'content-type': 'application/json; charset=utf-8' },
        body: JSON.stringify(reply.body) });
      return;
    }
    const api = /^\/(session|auth|logout|fleet|audit|denials|health|tokens|tools|mesh|enroll|grants|mcp|mcp\/all|events|ops)(\/|$)/.test(url.pathname);
    if (api) {
      let tool = '';
      try { tool = bodyOf(request)?.request?.params?.name ?? ''; } catch { /* not a JSON body */ }
      log(`a11y-probe: no fixture for ${request.method()} ${url.pathname}${tool ? ` (${tool})` : ''}`);
      await route.fulfill({ status: 500, headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ error: 'a11y_probe_fixture_missing' }) });
      return;
    }
    await route.continue();
  });
}

// ---------------------------------------------------------------------------------------------
// Navigation and checks.
// ---------------------------------------------------------------------------------------------
const settle = (page, ms = 250) => page.waitForTimeout(ms);

async function boot(page, origin) {
  const response = await page.goto(origin + '/', { waitUntil: 'domcontentloaded', timeout: 30_000 });
  if (!response || !response.ok()) throw new Error(`GET / answered ${response ? response.status() : 'nothing'}`);
  await page.locator('nav.rail').waitFor({ state: 'visible', timeout: 15_000 });
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ state: 'visible', timeout: 15_000 });
  // The fleet read must land before the machine destination has a chosen machine to show.
  await page.waitForFunction(() => document.querySelectorAll('.machine-work-card').length > 0, null, { timeout: 15_000 });
  await settle(page, 400);
}

/** Boot at phone width: the rail lives behind the Navigation button, the tab bar is the visible nav. */
async function bootNarrow(page, origin) {
  const response = await page.goto(origin + '/', { waitUntil: 'domcontentloaded', timeout: 30_000 });
  if (!response || !response.ok()) throw new Error(`GET / answered ${response ? response.status() : 'nothing'}`);
  await page.locator('nav.mobile-tabbar').waitFor({ state: 'visible', timeout: 15_000 });
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ state: 'visible', timeout: 15_000 });
  await page.waitForFunction(() => document.querySelectorAll('.machine-work-card').length > 0, null, { timeout: 15_000 });
  await settle(page, 400);
}

async function bootOps(page, origin) {
  const response = await page.goto(origin + '/', { waitUntil: 'domcontentloaded', timeout: 30_000 });
  if (!response || !response.ok()) throw new Error(`GET / answered ${response ? response.status() : 'nothing'}`);
  await page.locator('.ops-workspace').waitFor({ state: 'visible', timeout: 15_000 });
  await settle(page, 500);
}

async function rail(page, label) {
  if (label === 'Device') {
    await page.locator('nav.rail .rail-context button').click();
    await page.locator('.device-page').waitFor({ state: 'visible', timeout: 10_000 });
    // No machine selected yet: the device page is its picker, and one Open chooses the machine
    // whose tab bar the rest of the probe measures.
    if ((await page.locator('nav.device-tabs').count()) === 0) {
      await page.locator('.device-page button[aria-label^="Open "]').first().click();
      await settle(page, 400);
    }
    try {
      await page.locator('nav.device-tabs button[aria-current="page"]').waitFor({ state: 'visible', timeout: 10_000 });
    } catch (error) {
      const state = await page.evaluate(() => ({
        hash: location.hash,
        devicePage: document.querySelectorAll('.device-page').length,
        deviceTabs: document.querySelectorAll('nav.device-tabs').length,
        text: (document.querySelector('main')?.innerText ?? '').slice(0, 600)
      }));
      throw new Error(`${error.message}\nstate ${JSON.stringify(state, null, 2)}`);
    }
    await settle(page);
    return;
  }
  await page.locator(`nav.rail button[title=${JSON.stringify(label)}]`).click();
  await page.waitForFunction(({ label }) => {
    const active = document.querySelector('nav.rail .rail-btn[aria-current="page"]');
    return active !== null && active.getAttribute('title') === label;
  }, { label }, { timeout: 10_000 });
  await settle(page);
}

async function deviceTab(page, label) {
  await page.locator('nav.device-tabs').getByRole('button', { name: label, exact: true }).click();
  await settle(page);
}

/** Tab from the current focus until `selector` is the active element; returns false if it never is. */
let lastTabTrail = [];
async function tabTo(page, selector, { start = null, max = 300 } = {}) {
  // A terminal keeps Tab as shell input, so a walk that starts inside the xterm textarea can
  // never leave it. Callers that measure something beside the terminal start from a control
  // before it, then tab forward with real key presses.
  if (start) await page.locator(start).first().focus();
  lastTabTrail = [];
  for (let i = 0; i < max; i += 1) {
    await page.keyboard.press('Tab');
    const stop = await page.evaluate((sel) => ({
      hit: document.activeElement?.matches(sel) ?? false,
      tag: document.activeElement?.tagName.toLowerCase() ?? '',
      className: typeof document.activeElement?.className === 'string' ? document.activeElement.className : ''
    }), selector);
    if (lastTabTrail.length < 40) lastTabTrail.push(stop);
    if (stop.hit) return i + 1;
  }
  return false;
}

/** The computed outline of the focused element, read as a person would see it. */
async function focusedOutline(page) {
  return page.evaluate(() => {
    const el = document.activeElement;
    if (!el) return null;
    const style = getComputedStyle(el);
    return {
      tag: el.tagName.toLowerCase(),
      className: typeof el.className === 'string' ? el.className : '',
      outlineStyle: style.outlineStyle,
      outlineWidth: style.outlineWidth,
      outlineColor: style.outlineColor,
      outlineOffset: style.outlineOffset,
      boxShadow: style.boxShadow,
      focusVisible: el.matches(':focus-visible')
    };
  });
}

// ---------------------------------------------------------------------------------------------
// 1 + 2: the terminal. Open a session, type a marker, read the screen reader layer back, and time
// the same burst with the option on and off.
// ---------------------------------------------------------------------------------------------
const MARKER = 'a11y-marker-61f2';

async function openTerminal(page) {
  await rail(page, 'Device');
  await deviceTab(page, 'Terminal');
  await page.locator('.terminal-workspace').waitFor({ state: 'visible', timeout: 10_000 });
  // The fixture has one session; the workspace attaches to what exists without a click.
  await page.locator('.term-host .xterm').waitFor({ state: 'visible', timeout: 15_000 });
  await settle(page, 500);
}

async function terminalLayer(page) {
  return page.evaluate(() => {
    const host = document.querySelector('.term-host');
    const acc = document.querySelector('.xterm-accessibility');
    const live = document.querySelector('.xterm-accessibility .live-region');
    const tree = document.querySelector('.xterm-accessibility-tree');
    const items = tree ? [...tree.querySelectorAll('[role="listitem"], li, [role="list"] > *')] : [];
    const text = tree ? tree.textContent ?? '' : '';
    const liveAttrs = live ? {
      role: live.getAttribute('role'), ariaLive: live.getAttribute('aria-live'),
      ariaAtomic: live.getAttribute('aria-atomic'), text: live.textContent ?? ''
    } : null;
    const hostAttrs = host ? {
      role: host.getAttribute('role'), ariaLabel: host.getAttribute('aria-label'),
      ariaLive: host.getAttribute('aria-live'), ariaAtomic: host.getAttribute('aria-atomic'),
      logInside: host.querySelectorAll('[role="log"]').length,
      liveInside: host.querySelectorAll('[aria-live]').length,
      accInside: host.querySelectorAll('.xterm-accessibility').length,
      liveRegions: host.querySelectorAll('.live-region').length
    } : null;
    return {
      accPresent: Boolean(acc),
      livePresent: Boolean(live),
      liveAttrs,
      liveRegionTexts: [...document.querySelectorAll('.live-region')].map((el) => ({
        text: el.textContent ?? '', ariaLive: el.getAttribute('aria-live'), className: el.className
      })),
      accHtml: acc ? acc.outerHTML.slice(0, 1200) : null,
      treeRole: tree?.getAttribute('role') ?? null,
      treeAriaLabel: tree?.getAttribute('aria-label') ?? null,
      itemCount: items.length,
      itemRoles: [...new Set(items.map((item) => item.getAttribute('role') ?? item.tagName.toLowerCase()))],
      textTail: text.slice(-400),
      hasMarker: text.includes('a11y-marker-61f2'),
      hostAttrs,
      xtermTextarea: Boolean(document.querySelector('.xterm-helper-textarea'))
    };
  });
}

const checks = [];
const results = { focusRings: [], dialogs: [], ariaCurrent: [], notes: [] };

function check(section, name, pass, evidence) {
  checks.push({ section, name, pass: Boolean(pass), evidence });
  log(`  ${pass ? 'PASS' : 'FAIL'} ${section} · ${name}${pass ? '' : ` :: ${JSON.stringify(evidence)}`}`);
}

async function terminalChecks(page) {
  log('a11y-probe: terminal screen-reader layer');
  await openTerminal(page);
  let layer = await terminalLayer(page);
  check('terminal', '.xterm-accessibility exists', layer.accPresent, { accPresent: layer.accPresent });
  check('terminal', '.live-region exists in it', layer.livePresent, layer.liveAttrs);
  check('terminal', 'live region is a polite/assertive region',
    layer.liveAttrs !== null && layer.liveAttrs.ariaLive !== null,
    layer.liveAttrs);
  check('terminal', 'tree is a role="list" of listitems',
    layer.treeRole === 'list' && layer.itemCount > 0,
    { treeRole: layer.treeRole, itemCount: layer.itemCount, itemRoles: layer.itemRoles });
  check('terminal', 'term-host is role="group" with an aria-label',
    layer.hostAttrs?.role === 'group' && Boolean(layer.hostAttrs?.ariaLabel),
    layer.hostAttrs);
  check('terminal', 'term-host carries no role="log"/aria-live of its own',
    layer.hostAttrs?.logInside === 0 && layer.hostAttrs?.liveInside <= 1 &&
      layer.hostAttrs?.ariaLive === null,
    { logInside: layer.hostAttrs?.logInside, liveInside: layer.hostAttrs?.liveInside,
      hostAriaLive: layer.hostAttrs?.ariaLive, hostAriaAtomic: layer.hostAttrs?.ariaAtomic });
  check('terminal', 'exactly one live region inside the host', layer.hostAttrs?.liveRegions === 1,
    { liveRegions: layer.hostAttrs?.liveRegions });

  // Typing first, Enter second: xterm's live region is its announcement channel for characters
  // the terminal did NOT echo, and for its too-much-output cap. An echoed line is deliberately
  // not repeated there (that would announce it twice), so the assertion after the echo is the
  // negative one: the marker is in the row tree and NOT in the live region.
  const textarea = page.locator('.xterm-helper-textarea');
  await textarea.focus();
  await page.keyboard.type(`echo ${MARKER}`);
  // The fixture shell echoes the line back down the stream.
  await page.keyboard.press('Enter');
  let readBack = false;
  try {
    await page.waitForFunction((marker) => {
      const tree = document.querySelector('.xterm-accessibility-tree');
      return tree !== null && (tree.textContent ?? '').includes(marker);
    }, MARKER, { timeout: 10_000 });
    readBack = true;
  } catch { /* the evidence below says what the tree held instead */ }
  await settle(page, 800);
  layer = await terminalLayer(page);
  check('terminal', 'typed marker appears in the accessibility tree', readBack && layer.hasMarker,
    { hasMarker: layer.hasMarker, textTail: layer.textTail, writes: shell.writes.slice(-3) });
  check('terminal', 'the echoed marker is not repeated in the live region (no double announcement)',
    !(layer.liveAttrs?.text ?? '').includes(MARKER),
    { liveText: layer.liveAttrs?.text ?? '', treeHasMarker: layer.hasMarker });
  results.notes.push({
    note: 'xterm 6 live region semantics',
    detail: 'The live region announces characters the terminal did not echo and the too-much-output cap; output rows are read from the role="list" tree. The marker is asserted in the tree and its absence from the live region is the no-double-announcement check.'
  });

  // 4a: the terminal's scroll region is a tab stop with the design system's ring.
  const tabs = await tabTo(page, '.terminal-screens', { start: '.tabbar button[role="tab"]' });
  const outline = tabs === false ? null : await focusedOutline(page);
  results.focusRings.push({ region: '.terminal-screens', reachedByTab: tabs, outline });
  check('focus-ring', '.terminal-screens has a visible outline on keyboard focus',
    outline !== null && outline.focusVisible && outline.outlineStyle !== 'none' &&
      parseFloat(outline.outlineWidth) >= 2,
    { tabs, outline, trail: tabs === false ? lastTabTrail : undefined });
}

// The frame measurement: one burst of output, rendered by the same page with the option on and
// off; long tasks and frame gaps are the cost a person feels.
async function benchVariant(page, origin, variant) {
  servedHtml = variant === 'on' ? html.toString() : htmlOff;
  await installBenchObservers(page);
  await boot(page, origin);
  await openTerminal(page);
  await page.evaluate(() => {
    window.__bench = { longtasks: [], frames: [], start: performance.now() };
    const observer = new PerformanceObserver((list) => {
      for (const entry of list.getEntries()) {
        window.__bench.longtasks.push({ start: entry.startTime, end: entry.startTime + entry.duration, duration: entry.duration });
      }
    });
    observer.observe({ type: 'longtask', buffered: false });
    const tick = () => { window.__bench.frames.push(performance.now()); requestAnimationFrame(tick); };
    requestAnimationFrame(tick);
    // A world without the accessibility layer has no row tree to watch; the mutation count is
    // the on-variant's proof that the layer processed the burst rather than merely existing.
    const tree = document.querySelector('.xterm-accessibility-tree');
    window.__bench.treeMutations = 0;
    if (tree) {
      new MutationObserver((records) => { window.__bench.treeMutations += records.length; })
        .observe(tree, { childList: true, subtree: true, characterData: true });
    }
  });
  await fetch(`${origin}/__bench?lines=2000&tag=${variant}`);
  await page.waitForFunction(() => {
    const bench = window.__bench;
    const lastData = window.__lastTerminalStreamData ?? 0;
    const lastTaskEnd = bench.longtasks.length ? Math.max(...bench.longtasks.map((task) => task.end)) : 0;
    const quietFrom = Math.max(lastData, lastTaskEnd, bench.start);
    return quietFrom > bench.start && performance.now() - quietFrom > 700;
  }, null, { timeout: 60_000, polling: 100 });
  return page.evaluate(() => {
    const bench = window.__bench;
    const end = performance.now();
    const frames = bench.frames.filter((at) => at >= bench.start);
    const gaps = frames.slice(1).map((at, i) => at - frames[i]);
    const tasks = bench.longtasks.filter((task) => task.end >= bench.start);
    const total = tasks.reduce((sum, task) => sum + task.duration, 0);
    return {
      linesRequested: 2000,
      elapsedMs: end - bench.start,
      longTasks: tasks.length,
      longTaskTotalMs: Math.round(total * 10) / 10,
      longTaskMaxMs: tasks.length ? Math.round(Math.max(...tasks.map((task) => task.duration)) * 10) / 10 : 0,
      frames: frames.length,
      frameMaxGapMs: gaps.length ? Math.round(Math.max(...gaps) * 10) / 10 : 0,
      framesOver50Ms: gaps.filter((gap) => gap > 50).length,
      treeMutations: bench.treeMutations,
      liveRegionText: document.querySelector('.xterm-accessibility .live-region')?.textContent ?? ''
    };
  });
}

async function installBenchObservers(page) {
  await page.addInitScript(() => {
    const Original = window.EventSource;
    if (!Original) return;
    window.__lastTerminalStreamData = 0;
    class TimedEventSource extends Original {
      constructor(...args) {
        super(...args);
        const terminal = String(args[0] ?? '').includes('/stream');
        if (!terminal) return;
        for (const type of ['output', 'end', 'fault']) {
          this.addEventListener(type, () => { window.__lastTerminalStreamData = performance.now(); });
        }
      }
    }
    window.EventSource = TimedEventSource;
  });
}

async function frameBench(browser, origin) {
  log('a11y-probe: screenReaderMode frame cost (2000 lines)');
  const runs = { on: [], off: [] };
  // One warm-up pair (JIT, font raster, Chromium's own caches), then six measured runs each,
  // alternated so a drift in machine load hits both variants rather than whichever ran second.
  const order = ['warmup-on', 'warmup-off', ...Array.from({ length: 6 }, () => ['on', 'off']).flat()];
  for (const entry of order) {
    const variant = entry.replace('warmup-', '');
    const measured = !entry.startsWith('warmup');
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'light' });
    const page = await context.newPage();
    await installPage(page, origin);
    const htmlForVariant = variant === 'on' ? html.toString() : htmlOff;
    servedHtml = htmlForVariant;
    try {
      const result = await benchVariant(page, origin, variant);
      if (measured) runs[variant].push(result);
      log(`  ${entry}: ${JSON.stringify({ elapsedMs: result.elapsedMs, longTaskTotalMs: result.longTaskTotalMs, longTaskMaxMs: result.longTaskMaxMs, frameMaxGapMs: result.frameMaxGapMs, treeMutations: result.treeMutations })}`);
    } catch (error) {
      if (measured) runs[variant].push({ error: String(error) });
      log(`  ${entry}: ERROR ${error}`);
    } finally {
      await context.close();
    }
  }
  const median = (values) => {
    const sorted = [...values].sort((a, b) => a - b);
    return sorted.length ? sorted[Math.floor(sorted.length / 2)] : null;
  };
  const summarize = (list) => {
    const ok = list.filter((run) => !run.error);
    return {
      runs: list,
      medianLongTaskTotalMs: median(ok.map((run) => run.longTaskTotalMs)),
      minLongTaskTotalMs: ok.length ? Math.min(...ok.map((run) => run.longTaskTotalMs)) : null,
      maxLongTaskTotalMs: ok.length ? Math.max(...ok.map((run) => run.longTaskTotalMs)) : null,
      medianElapsedMs: median(ok.map((run) => run.elapsedMs)),
      medianFrameMaxGapMs: median(ok.map((run) => run.frameMaxGapMs)),
      medianTreeMutations: median(ok.map((run) => run.treeMutations))
    };
  };
  const on = summarize(runs.on);
  const off = summarize(runs.off);
  const ratio = (a, b) => (a !== null && b ? Math.round((a / b) * 100) / 100 : null);
  // The host is shared: pairing each on-run with the off-run that followed it cancels the drift
  // in machine load better than the ratio of two independent medians does.
  const paired = runs.on
    .map((run, index) => (run.error || runs.off[index]?.error ? null : run.longTaskTotalMs / runs.off[index].longTaskTotalMs))
    .filter((value) => value !== null && Number.isFinite(value));
  const bench = {
    lines: 2000, runsPerVariant: runs.on.length, settleMs: 700,
    on, off,
    ratioLongTaskTotal: ratio(on.medianLongTaskTotalMs, off.medianLongTaskTotalMs),
    ratioLongTaskTotalPaired: paired.length ? Math.round(median(paired) * 100) / 100 : null,
    pairedRatios: paired.map((value) => Math.round(value * 100) / 100),
    ratioElapsed: ratio(on.medianElapsedMs, off.medianElapsedMs),
    ratioFrameMaxGap: ratio(on.medianFrameMaxGapMs, off.medianFrameMaxGapMs)
  };
  check('frame-cost', 'screenReaderMode measured in both variants',
    on.medianElapsedMs !== null && off.medianElapsedMs !== null, bench);
  check('frame-cost', 'the a11y layer processed the burst (row-tree mutations)', (on.medianTreeMutations ?? 0) > 0,
    { onMutations: on.medianTreeMutations, offMutations: off.medianTreeMutations });
  const capped = on.runs.filter((run) => (run.liveRegionText ?? '').length > 0);
  check('frame-cost', 'the a11y layer caps announcements instead of reading the whole burst', capped.length > 0,
    { liveRegionText: capped[0]?.liveRegionText ?? null });
  return bench;
}

// ---------------------------------------------------------------------------------------------
// 3: the Ops artifact sheet's focus management.
// ---------------------------------------------------------------------------------------------
async function artifactSheetChecks(page) {
  log('a11y-probe: artifact sheet focus management');
  const frameLink = page.locator('.ops-frame-link').first();
  let opened = true;
  try { await frameLink.waitFor({ state: 'visible', timeout: 10_000 }); } catch { opened = false; }
  check('artifact-sheet', 'a frame link exists to open the sheet', opened, { count: await page.locator('.ops-frame-link').count() });
  if (!opened) return;
  await frameLink.focus();
  const triggerHandle = await frameLink.elementHandle();
  await frameLink.press('Enter');
  const sheet = page.locator('.ops-artifact-sheet');
  await sheet.waitFor({ state: 'visible', timeout: 5_000 });
  await settle(page, 200);
  const open = await sheet.getAttribute('data-open');
  const dialog = page.locator('.ops-sheet-inner');
  const modal = await dialog.getAttribute('aria-modal');
  check('artifact-sheet', 'sheet opens as a modal dialog', open === 'true' && modal === 'true', { open, modal });
  const active = await page.evaluate(() => ({
    tag: document.activeElement?.tagName.toLowerCase(),
    className: typeof document.activeElement?.className === 'string' ? document.activeElement.className : '',
    text: document.activeElement?.textContent?.trim() ?? ''
  }));
  check('artifact-sheet', 'focus lands on Close', active.tag === 'button' && active.className.includes('ops-sheet-close'), active);

  // Tab from Close must stay inside; Shift+Tab from Close must wrap to the last focusable.
  await page.keyboard.press('Tab');
  const afterTab = await page.evaluate(() => ({
    inSheet: document.querySelector('.ops-sheet-inner')?.contains(document.activeElement) ?? false,
    className: typeof document.activeElement?.className === 'string' ? document.activeElement.className : ''
  }));
  await page.locator('.ops-sheet-close').focus();
  await page.keyboard.press('Shift+Tab');
  const afterShiftTab = await page.evaluate(() => ({
    inSheet: document.querySelector('.ops-sheet-inner')?.contains(document.activeElement) ?? false,
    className: typeof document.activeElement?.className === 'string' ? document.activeElement.className : ''
  }));
  check('artifact-sheet', 'Tab stays inside the sheet', afterTab.inSheet, afterTab);
  check('artifact-sheet', 'Shift+Tab from Close wraps to the sheet\'s last stop', afterShiftTab.inSheet, afterShiftTab);

  await page.keyboard.press('Escape');
  await settle(page, 300);
  const closed = (await sheet.getAttribute('data-open')) === 'false' && await sheet.isHidden();
  const returned = await page.evaluate(() => {
    const active = document.activeElement;
    const link = document.querySelector('.ops-frame-link');
    return { same: active === link, tag: active?.tagName.toLowerCase(), className: active?.className };
  });
  const triggerStillFocused = triggerHandle ? await triggerHandle.evaluate((el) => el === document.activeElement) : false;
  check('artifact-sheet', 'Escape closes it', closed, { closed });
  check('artifact-sheet', 'focus returns to the trigger', returned.same || triggerStillFocused, returned);

  // 4b: the Ops timeline scroll region.
  await tabTo(page, '.ops-timeline-scroll');
  const outline = await focusedOutline(page);
  results.focusRings.push({ region: '.ops-timeline-scroll', outline });
  check('focus-ring', '.ops-timeline-scroll has a visible outline on keyboard focus',
    outline !== null && outline.focusVisible && outline.outlineStyle !== 'none' && parseFloat(outline.outlineWidth) >= 2,
    outline);
}

// ---------------------------------------------------------------------------------------------
// 4: the remaining scroll regions and the synthetic file-diff rule.
// ---------------------------------------------------------------------------------------------
async function hubScrollRegionChecks(page) {
  log('a11y-probe: scroll-region focus rings');
  // Runs history.
  await rail(page, 'Activity');
  await settle(page, 500);
  // Activity's inspector: open the first disclosure row, then the inspector body is a tab stop.
  const row = page.locator('button.audit-row, .audit-row button, .activity-row button').first();
  if (await row.count()) { await row.click().catch(() => {}); await settle(page, 300); }
  if (await page.locator('.activity-inspector-body').count()) {
    await tabTo(page, '.activity-inspector-body');
    const outline = await focusedOutline(page);
    results.focusRings.push({ region: '.activity-inspector-body', outline });
    check('focus-ring', '.activity-inspector-body has a visible outline on keyboard focus',
      outline !== null && outline.focusVisible && outline.outlineStyle !== 'none' && parseFloat(outline.outlineWidth) >= 2,
      outline);
  } else {
    check('focus-ring', '.activity-inspector-body is reachable', false, { note: 'no inspector opened from the Activity page' });
  }
  // Runs history.
  await rail(page, 'Device');
  await deviceTab(page, 'Runs');
  if (await page.locator('.runs-history').count()) {
    await tabTo(page, '.runs-history');
    const outline = await focusedOutline(page);
    results.focusRings.push({ region: '.runs-history', outline });
    check('focus-ring', '.runs-history has a visible outline on keyboard focus',
      outline !== null && outline.focusVisible && outline.outlineStyle !== 'none' && parseFloat(outline.outlineWidth) >= 2,
      outline);
  } else {
    check('focus-ring', '.runs-history is reachable', false, { note: 'no run history drew' });
  }
}

// The Files page's diff pane only renders in device-local context (it needs a panel token), so
// this leg loads the same bundle at the device's legacy mount and answers the panel's bootstrap
// and diff reads. The scroll region is then the component's own, not a stand-in element.
async function filesDiffCheck(browser, origin) {
  log('a11y-probe: files diff scroll region (device-local mount)');
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'light' });
  const page = await context.newPage();
  await installPage(page, origin);
  servedHtml = html.toString();
  try {
    const response = await page.goto(origin + '/console-app', { waitUntil: 'domcontentloaded', timeout: 30_000 });
    if (!response || !response.ok()) throw new Error(`GET /console-app answered ${response ? response.status() : 'nothing'}`);
    await page.locator('nav.rail').waitFor({ state: 'visible', timeout: 15_000 });
    await page.waitForFunction(() => document.querySelectorAll('.machine-work-card').length > 0, null, { timeout: 15_000 });
    await settle(page, 400);
    await rail(page, 'Device');
    await deviceTab(page, 'Files');
    await settle(page, 600);
    const entry = page.locator('button, [role="button"]').filter({ hasText: 'notes.txt' }).first();
    if ((await entry.count()) === 0) throw new Error('no notes.txt entry in the Files list');
    await entry.click();
    await page.waitForTimeout(600);
    const show = page.getByRole('button', { name: 'Show change' }).first();
    await show.waitFor({ state: 'visible', timeout: 10_000 });
    await show.click();
    await page.locator('.files-diff-text').waitFor({ state: 'visible', timeout: 10_000 });
    await show.focus();
    const tabs = await tabTo(page, '.files-diff-text', { max: 30 });
    const outline = tabs === false ? null : await focusedOutline(page);
    results.focusRings.push({ region: '.files-diff-text', reachedByTab: tabs, outline });
    check('focus-ring', '.files-diff-text has a visible outline on keyboard focus',
      outline !== null && outline.focusVisible && outline.outlineStyle !== 'none' &&
        parseFloat(outline.outlineWidth) >= 2,
      { tabs, outline, trail: tabs === false ? lastTabTrail : undefined });
  } catch (error) {
    check('focus-ring', '.files-diff-text is reachable', false, { error: String(error) });
  } finally {
    await context.close();
  }
}

// ---------------------------------------------------------------------------------------------
// 5: aria-current per navigation landmark with the phone drawer open.
// ---------------------------------------------------------------------------------------------
async function ariaCurrentCheck(browser, origin) {
  log('a11y-probe: aria-current per nav landmark (390px drawer open)');
  const context = await browser.newContext({ viewport: { width: 390, height: 844 } });
  const page = await context.newPage();
  await installPage(page, origin);
  servedHtml = html.toString();
  try {
    await bootNarrow(page, origin);
    await page.locator('button[aria-label="Navigation"]').click();
    await settle(page, 300);
    const navs = await page.evaluate(() =>
      [...document.querySelectorAll('nav')].map((nav) => ({
        label: nav.getAttribute('aria-label') ?? '',
        className: nav.className,
        current: [...nav.querySelectorAll('[aria-current]')].map((el) => ({
          value: el.getAttribute('aria-current'),
          text: (el.textContent ?? '').trim().slice(0, 40)
        }))
      }))
    );
    results.ariaCurrent.push(...navs);
    for (const nav of navs) {
      check('aria-current', `nav "${nav.label || nav.className}" carries at most one aria-current`,
        nav.current.length <= 1, nav);
    }
    // And the device page's own machine tab: one marker in its tab bar, none in the global rail.
    // The drawer is open over the page; the machine destination is inside it.
    await page.locator('nav.rail .rail-context button').click();
    await page.locator('.device-page').waitFor({ state: 'visible', timeout: 10_000 });
    await settle(page, 300);
    if (!(await page.locator('nav.rail').isVisible())) {
      await page.locator('button[aria-label="Navigation"]').click();
      await settle(page, 300);
    }
    const deviceNavs = await page.evaluate(() =>
      [...document.querySelectorAll('nav')].map((nav) => ({
        label: nav.getAttribute('aria-label') ?? '', className: nav.className,
        current: [...nav.querySelectorAll('[aria-current]')].map((el) => (el.textContent ?? '').trim().slice(0, 40))
      }))
    );
    results.ariaCurrent.push(...deviceNavs);
    for (const nav of deviceNavs) {
      check('aria-current', `device page nav "${nav.label || nav.className}" carries at most one aria-current`,
        nav.current.length <= 1, nav);
    }
  } finally {
    await context.close();
  }
}

// ---------------------------------------------------------------------------------------------
// The run.
// ---------------------------------------------------------------------------------------------
const { server, origin } = await startServer();
log(`a11y-probe: page at ${origin} (stubbed console; dist sha256 ${htmlSha.slice(0, 16)}…)`);
const browser = await chromium.launch({
  executablePath: EXECUTABLE, headless: true, timeout: 120_000,
  args: ['--no-sandbox', '--disable-dev-shm-usage']
});
let exitCode = 0;
const started = Date.now();
try {
  // The hub tree: terminal layer, scroll regions, phone drawer.
  {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'light' });
    const page = await context.newPage();
    await installPage(page, origin);
    servedHtml = html.toString();
    try {
      await boot(page, origin);
      await terminalChecks(page);
    } catch (error) {
      check('terminal', 'terminal page was reachable', false, { error: String(error) });
    }
    await context.close();
  }
  {
    const context = await browser.newContext({ viewport: { width: 1280, height: 900 }, colorScheme: 'light' });
    const page = await context.newPage();
    await installPage(page, origin);
    servedHtml = html.toString();
    try {
      await boot(page, origin);
      await hubScrollRegionChecks(page);
    } catch (error) {
      check('focus-ring', 'hub scroll regions were reachable', false, { error: String(error) });
    }
    await context.close();
  }
  {
    // The Ops artifact sheet is the phone carrier (app.css hides it above 639px), so this leg is
    // the 390 layout, where the sheet is a real bottom sheet.
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, colorScheme: 'light' });
    const page = await context.newPage();
    await installPage(page, origin);
    servedHtml = htmlOps;
    try {
      await bootOps(page, origin);
      await artifactSheetChecks(page);
    } catch (error) {
      check('artifact-sheet', 'ops workspace was reachable', false, { error: String(error) });
    }
    await context.close();
  }
  await ariaCurrentCheck(browser, origin);
  await filesDiffCheck(browser, origin);
  if (!process.env.A11Y_BROWSER_SKIP_BENCH) {
    const bench = await frameBench(browser, origin);
    results.bench = bench;
  }
} catch (error) {
  log(`a11y-probe: run failed: ${error?.stack ?? error}`);
  exitCode = 2;
} finally {
  await browser.close();
  await new Promise((resolve) => { server.close(resolve); server.closeAllConnections?.(); });
}

const failed = checks.filter((entry) => !entry.pass);
if (failed.length) exitCode = 1;
const report = {
  generatedAt: new Date().toISOString(),
  dist: DIST_INDEX,
  distSha256: htmlSha,
  chromium: EXECUTABLE,
  // The host is shared by other agents' builds: a timing number without the load that produced
  // it is a number pretending to be a measurement.
  hostLoad: (() => { try { return readFileSync('/proc/loadavg', 'utf8').trim(); } catch { return null; } })(),
  durationMs: Date.now() - started,
  exitCode,
  summary: { checks: checks.length, passed: checks.length - failed.length, failed: failed.length },
  checks,
  focusRings: results.focusRings,
  ariaCurrent: results.ariaCurrent,
  benchmark: results.bench ?? null,
  notes: results.notes
};
await mkdir(path.dirname(OUT_JSON), { recursive: true });
await writeFile(OUT_JSON, JSON.stringify(report, null, 2) + '\n');
await mkdir(path.dirname(OUT_LOG), { recursive: true });
await writeFile(OUT_LOG, logLines.join('\n') + '\n');
log(`a11y-probe: ${checks.length - failed.length}/${checks.length} checks passed; report ${OUT_JSON}; log ${OUT_LOG}`);
process.exit(exitCode);
