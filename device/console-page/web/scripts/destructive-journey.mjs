#!/usr/bin/env node
// THE DESTRUCTIVE JOURNEY SIMULATION.
//
// browser-gate.mjs proves the page's ordinary paths end to end. This script walks the six
// operator actions that are irreversible (or hard to undo) and that had no browser evidence:
// ending a process, removing a machine, saving a file, the plugin lifecycle, the workspace
// policy and its device grant, and restarting the app. Each one is driven through the real
// built page in a real Chromium against a loopback fixture, so what is recorded is what the
// page actually did: what it asked, what it confirmed, what it said afterwards, and how many
// steps the path took.
//
//   node scripts/destructive-journey.mjs
//
// The launch and fixture shape follow browser-gate.mjs (the same owned Chromium resolution,
// the same persistent-context settings, a loopback HTTP server for the page and the routes
// Playwright answers). Only the routes these journeys touch are answered here; anything else
// is recorded as an unhandled fixture request and fails the run at the end.
//
// Environment:
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH  the owned Chromium to launch (an explicit override wins)
//   DESTRUCTIVE_OUT                     where the JSON result and the screenshots go
//                                       (default /mnt/build/page-redesign)

import { chromium } from 'playwright';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, statfsSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import http from 'node:http';
import { homedir, tmpdir } from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const DIST_INDEX = path.join(WEB, 'dist', 'index.html');
const OUT = process.env.DESTRUCTIVE_OUT
  ? path.resolve(process.env.DESTRUCTIVE_OUT)
  : '/mnt/build/page-redesign';
const SHOTS = path.join(OUT, 'destructive-shots');
const RESULT_FILE = path.join(OUT, 'destructive-results.json');

// The browser is found before it is blamed (same order as browser-gate): an explicit override,
// then Playwright's own answer, then the newest intact revision in its cache.
function findChromium() {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) {
    return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  }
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
  throw new Error('destructive-journey: no installed Chromium; set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH');
}
// Chrome writes thousands of small cache files while it starts; the profile goes on the
// roomiest tmpfs when there is one, exactly as the gate does.
function profileRoot() {
  const name = `destructive-journey-${process.pid}-${Date.now()}`;
  try {
    const shm = statfsSync('/dev/shm');
    if (shm.bavail * shm.bsize > 1 << 30) return path.join('/dev/shm', name);
  } catch {}
  return path.join(tmpdir(), name);
}

const indexHtml = await readFile(DIST_INDEX).catch((error) => {
  console.error(`destructive-journey: cannot read ${DIST_INDEX}: ${error.message}`);
  console.error('destructive-journey: build the page first: cd device/console-page/web && npm run build');
  process.exit(2);
});
const htmlSha256 = createHash('sha256').update(indexHtml).digest('hex');

await mkdir(SHOTS, { recursive: true });

// ---------------------------------------------------------------------------------------------
// The fixture.
//
// Two machines is the smallest fleet that can show a removal: one stays selectable while the
// other is deleted. Every answer below is a local, synthetic UI fixture - no real device, no
// real credential, and no real process is ever signalled.
// ---------------------------------------------------------------------------------------------

const TOKEN = 'destructive-journey-operator-token';
const MAIN_ID = 'a'.repeat(64);
const SECOND_ID = 'b'.repeat(64);
const UNKNOWN_ID = 'c'.repeat(64);
const MAIN_NAME = 'DESKTOP-JOURNEY';
const SECOND_NAME = 'DESKTOP-SECOND';
const NOW = Date.now();

const machine = (id, name, extra = {}) => ({
  id,
  name,
  online: true,
  version: '0.3.42',
  services: [],
  last_seen_ms: NOW,
  last_frame_ms: NOW,
  registered_at_ms: NOW - 86_400_000,
  today: { client_calls: 4, failed: 0 },
  host: {
    os: { name: 'Linux', release: '6.8.0', arch: 'x64' },
    machine: name.toLowerCase(),
    uptime_s: 3_600,
    cpu: { cores: 8 },
    memory: { total_bytes: 16 * 1024 ** 3, available_bytes: 8 * 1024 ** 3 },
    disks: [],
    sessions: [{ id: 1, user: 'operator', state: 'active' }],
    helper: { registered: true, pid: 501, session: 1 }
  },
  update: { current: '0.3.42', verdict: null, last_update: null, last_check: null },
  ...extra
});

// The mutable facts the journeys change. The page is the only client, so this is the whole
// "server state" the simulation needs.
const state = {
  signedIn: false,
  fleet: [machine(MAIN_ID, MAIN_NAME), machine(SECOND_ID, SECOND_NAME)],
  workspace: { policy: 'open', granted: [] },
  processes: [
    { pid: 0, name: '[System Process]', memory_kb: 0 },
    { pid: 4, name: 'System', memory_kb: 0 },
    { pid: 224, name: 'Registry', memory_kb: 0 },
    { pid: 4242, name: 'nginx.exe', memory_kb: 82_000 },
    { pid: 9001, name: 'summrise-console.exe', memory_kb: 12_288 }
  ],
  files: new Map([
    ['notes.txt', 'first line\nsecond line\n'],
    ['locked.txt', 'the console may not write this\n']
  ]),
  plugins: [],
  pluginSeq: 0,
  /**
   * The page's hidden work session and transaction (B2b). The device keeps the page's umbrella in
   * a dedicated pty session marked by its goal; these journeys never open Terminal, so every
   * session here is that hidden one, and every Required no-session call must carry its txn id.
   */
  work: { seq: 0, sessions: new Map(), txns: new Map() }
};

// What the fixture observed, per scenario: the calls are the evidence a step actually reached
// the machine, not just the page.
const observed = {
  http: [],   // { method, path, body }
  mcp: []     // { name, args }
};
const unhandled = [];
const pluginRecord = (namespace, name, tools = 2) => ({
  id: `plugin-${namespace}`,
  namespace,
  name,
  version: '1.0.0',
  description: 'A fixture plugin for the destructive journey.',
  state: 'running',
  tools,
  path: `/opt/plugins/${namespace}`,
  last_error: null
});

const text = (value) => ({
  result: { content: [{ type: 'text', text: typeof value === 'string' ? value : JSON.stringify(value) }] }
});
const refused = (message) => ({
  result: { isError: true, content: [{ type: 'text', text: message }] }
});

// The page's `TxnPolicy::Required` tools that name no session (mirrors
// `device/core/src/registry/txn.rs`; `terminal.*`/`txn.*`/exempt tools are deliberately absent).
const REQUIRED_NO_SESSION = new Set([
  'browser.close', 'browser.eval', 'browser.navigate', 'browser.open', 'browser.screenshot',
  'browser.shutdown', 'files.list', 'files.mkdir', 'files.read', 'files.write', 'host.restart',
  'memory.list', 'memory.search', 'monitor.add', 'monitor.probe', 'monitor.remove', 'plugins.add',
  'plugins.logs', 'plugins.remove', 'plugins.restart', 'runs.exec', 'screen.capture',
  'system.net_test', 'system.process_kill'
]);
const SESSION_REQUIRED = (name) =>
  `${name}: session_required: this call must ride a session: create one with \`terminal.create\`, then \`txn.begin {session, purpose}\` and pass \`txn\` on calls that name no session`;

/** One MCP tools/call, answered from the fixture like a device would. */
function mcpReply(name, args) {
  observed.mcp.push({ name, args });
  const work = state.work;
  // **THE DEVICE'S TXN GATE, MIRRORED.** A Required no-session call without the page's working
  // transaction is refused exactly as a real target refuses it; a missing `txn` argument fails the
  // journey rather than being silently accepted by the fixture.
  if (REQUIRED_NO_SESSION.has(name) && !work.txns.has(String(args.txn ?? ''))) {
    return refused(SESSION_REQUIRED(name));
  }
  switch (name) {
    case 'terminal.create': {
      // Only the page's umbrella passes a goal; an operator New session passes none. Keeping the
      // hidden session out of the operator count is what lets the real page's filter be observed.
      if (typeof args.goal === 'string' && args.goal.length > 0) {
        work.seq += 1;
        const id = `journey-work-${work.seq}`;
        work.sessions.set(id, { txn: null, goal: args.goal });
        return text({ id });
      }
      return text({ id: 'journey-pty-1' });
    }
    case 'txn.begin': {
      const session = String(args.session ?? '');
      const hidden = work.sessions.get(session);
      if (hidden) {
        const txn = `journey-work-txn-${work.seq}`;
        hidden.txn = txn;
        work.txns.set(txn, session);
        return text({ txn, started_at_ms: NOW, goal_at_start: null });
      }
      return text({ txn: `journey-txn-${session}`, started_at_ms: NOW, goal_at_start: null });
    }
    case 'txn.commit':
    case 'txn.abort': {
      const txn = String(args.txn ?? '');
      work.txns.delete(txn);
      for (const entry of work.sessions.values()) if (entry.txn === txn) entry.txn = null;
      return text({ txn, state: name === 'txn.commit' ? 'committed' : 'aborted' });
    }
    case 'terminal.list':
      return text(
        [...work.sessions].map(([id, entry]) => ({
          id,
          kind: 'pty',
          started_at_ms: NOW,
          holder: { kind: 'mesh', token_id: null },
          goal: { text: entry.goal, by: { kind: 'mesh', token_id: null }, at_ms: NOW }
        }))
      );
    case 'terminal.close': {
      const id = String(args.id ?? '');
      const hidden = work.sessions.get(id);
      if (hidden) {
        work.sessions.delete(id);
        if (hidden.txn) work.txns.delete(hidden.txn);
        return text({ closed: true, txn_aborted: hidden.txn });
      }
      return text({ closed: true });
    }
    case 'terminal.read':
      return text({ data: '', cursor: 0 });
    case 'terminal.write':
    case 'terminal.resize':
      return text({});
    case 'terminal.screen':
      return text({ lines: [] });
    case 'system.process_list':
      return text(state.processes);
    case 'system.process_kill': {
      const pid = Number(args.pid);
      if (pid === 4242) {
        state.processes = state.processes.filter((entry) => entry.pid !== pid);
        return text({ killed: [pid], failed: [] });
      }
      // A process the platform will not let the app signal: the page must report the reason.
      return text({ killed: [], failed: [{ pid, reason: 'Access is denied. The process is owned by another user.' }] });
    }
    case 'host.restart':
      return text({ restarting: true });
    case 'system.net_test':
      return text({ ok: true, reachable: true });
    case 'host.facts':
      return text({
        os: { name: 'Linux', release: '6.8.0', arch: 'x64' },
        machine: 'journey-host',
        uptime_s: 3_600,
        cpu: { cores: 8 },
        memory: { total_bytes: 16 * 1024 ** 3, available_bytes: 8 * 1024 ** 3 },
        disks: [],
        sessions: [],
        helper: { registered: true, pid: 501, session: 1 }
      });
    case 'monitor.list':
      return text([]);
    case 'forward.list':
      return text([]);
    case 'files.list':
      return text([...state.files.keys()].map((name) => ({
        name,
        kind: 'file',
        len: Buffer.byteLength(state.files.get(name))
      })));
    case 'files.read':
      return state.files.has(String(args.path))
        ? text(state.files.get(String(args.path)))
        : refused(`files.read: no such file: ${args.path}`);
    case 'files.write': {
      const file = String(args.path);
      if (file === 'locked.txt') return refused('files.write: the file is read-only');
      state.files.set(file, String(args.content));
      return text({ path: file, bytes: Buffer.byteLength(String(args.content)) });
    }
    case 'files.mkdir':
      return text({ path: String(args.path) });
    case 'plugins.list':
      return text(state.plugins);
    case 'plugins.inspect':
      return text({
        id: 'plugin-hello',
        namespace: 'hello',
        name: 'Hello',
        version: '1.0.0',
        description: 'A fixture plugin for the destructive journey.'
      });
    case 'plugins.add': {
      state.pluginSeq += 1;
      const plugin = pluginRecord('hello', 'Hello');
      state.plugins = [...state.plugins, plugin];
      return text({ plugin, tools: 2 });
    }
    case 'plugins.logs':
      return text({ lines: ['hello: started', 'hello: tool called twice'] });
    case 'plugins.restart': {
      const plugin = state.plugins.find((entry) => entry.namespace === args.namespace) ?? pluginRecord('hello', 'Hello');
      plugin.state = 'running';
      return text({ plugin });
    }
    case 'plugins.remove':
      state.plugins = state.plugins.filter((entry) => entry.namespace !== args.namespace);
      return text({ removed: true });
    case 'runs.exec':
      return text({ id: 'journey-run-1', exit_code: 0, timed_out: false, duration_ms: 1, stdout: '', stderr: '', truncated: false, history_recorded: true });
    case 'runs.list':
      return text([]);
    case 'runs.get':
      return text({ id: String(args.id ?? 'journey-run-1'), command: 'echo', args: [], cwd: '.', exit_code: 0, timed_out: false, duration_ms: 1, started_at_ms: NOW, stdout_bytes: 0, stderr_bytes: 0 });
    case 'runs.status':
      return text({ id: String(args.id ?? 'journey-run-1'), state: 'succeeded', exit_code: 0, output: '', cursor: 0, next_cursor: null, truncated: false, pruned: false, history_recorded: true });
    case 'memory.list':
    case 'memory.search':
      return text({ ok: true, results: [] });
    case 'monitor.add':
      return text({ ok: true, target: { id: 'journey-watch', host: String(args.host ?? ''), port: Number(args.port ?? 0) } });
    case 'monitor.remove':
      return text({ removed: true });
    case 'monitor.probe':
      return text({ ok: true, status: 200 });
    case 'monitor.status':
      return text({ ok: true, up_now: true });
    case 'browser.list':
      return text([]);
    case 'browser.open':
    case 'browser.navigate':
      return text({ target: 'journey-browser-page' });
    case 'browser.eval':
      return text({ ok: true, value: null });
    case 'browser.screenshot':
      return text({ data: '', bytes: 0 });
    case 'browser.close':
      return text({ closed: true });
    case 'browser.shutdown':
      return text({ stopped: true });
    case 'screen.capture':
      return text({ data: '', width: 1, height: 1 });
    default:
      return refused(`unknown tool: ${name}`);
  }
}

// The console's static tool registry, as `GET /tools` serves it (D1/O21): the page's one catalogue.
const TOOLS = [
  ['system.process_list', 'List the machine processes', false],
  ['system.process_kill', 'End one process', true],
  ['host.restart', 'Restart the app through its launcher', true],
  ['host.facts', 'Read the machine facts', false],
  ['monitor.list', 'List watched services', false],
  ['forward.list', 'List forward rules', false],
  ['files.list', 'List a directory', false],
  ['files.read', 'Read a file', false],
  ['files.write', 'Write a file', true],
  ['files.mkdir', 'Create a directory', false],
  ['plugins.list', 'List plugins', false],
  ['plugins.inspect', 'Inspect a plugin', false],
  ['plugins.add', 'Add and run a plugin', true],
  ['plugins.logs', 'Read a plugin log', false],
  ['plugins.restart', 'Restart a plugin', true],
  ['plugins.remove', 'Remove a plugin', true]
].map(([name, description, destructive]) => ({
  name,
  description,
  inputSchema: { type: 'object', properties: {} },
  source: 'builtin',
  capability: name.split('.')[0],
  destructive
}));

const json = (body, status = 200) => ({ status, body });
const bodyOf = (request) => {
  try {
    return request.postDataJSON() ?? {};
  } catch {
    return {};
  }
};

/** One console HTTP route, answered from the fixture. `undefined` means this fixture has none. */
function apiReply(request, url) {
  const method = request.method();
  const pathname = url.pathname;
  observed.http.push({ method, path: pathname, body: method === 'GET' ? null : bodyOf(request) });

  if (method === 'POST' && pathname === '/auth') {
    if (bodyOf(request).token !== TOKEN) return json({ error: 'invalid_token' }, 401);
    state.signedIn = true;
    return json({ token: TOKEN, expires_at_ms: NOW + 3_600_000 });
  }
  if (method === 'GET' && pathname === '/session') {
    return json(state.signedIn
      ? { authenticated: true, email: 'operator@destructive.test', via: 'token' }
      : { authenticated: false, access: { configured: false } });
  }
  if (method === 'POST' && pathname === '/logout') {
    state.signedIn = false;
    return json({ access_logout: null });
  }
  if (method === 'GET' && pathname === '/health') {
    return json({ status: 'ok', devices: state.fleet.length, online: state.fleet.length, version: 'destructive-journey', uptime_s: 3_600 });
  }
  if (method === 'GET' && pathname === '/fleet') return json(state.fleet);
  if (method === 'GET' && pathname === '/installer') return json({ available: false });
  // The device-local bootstrap probe: a console-served page has no such route, so 404 is the
  // honest answer (the same one browser-gate gives).
  if (method === 'GET' && pathname === '/api/panel/bootstrap') return json({ error: 'not_found' }, 404);
  // The activity window and the machine's journal: empty reads, honest zero shapes.
  if (method === 'GET' && pathname === '/audit') return json([]);
  if (method === 'GET' && pathname === '/audit/day') {
    return json({ client_calls: 0, failed: 0, console: 0, console_failed: 0, poll: 0, poll_failed: 0,
      unattributed: 0, unattributed_failed: 0, day_start_ms: NOW - (NOW % 86_400_000), since_ms: null,
      bounded: false, scan_limit: null });
  }
  if (method === 'GET' && pathname === '/audit/source') {
    return json({ file: 'audit.jsonl', bytes: 0, max_bytes: 64 * 1024 * 1024, rotations: 0 });
  }
  const connectionsRoute = /^\/fleet\/([^/]+)\/connections$/.exec(pathname);
  if (method === 'GET' && connectionsRoute) return json([]);
  if (method === 'GET' && pathname === '/journal/day') {
    const zero = { calls: 0, failed: 0 };
    return json({ device: url.searchParams.get('device') ?? '', journal: false, day_start_ms: 0, day_end_ms: 0,
      oldest_seq: 0, last_seq: 0, scanned: 0, more: false, read_at_ms: NOW,
      calls: { console: zero, panel: zero, mesh: zero, loopback: zero, unknown: zero }, unknown: false });
  }
  if (method === 'GET' && pathname === '/journal/read') {
    return json({ device: url.searchParams.get('device') ?? '', journal: false, oldest_seq: 0, last_seq: 0,
      rows: [], more: false, read_at_ms: NOW, unknown: false });
  }
  if (method === 'GET' && pathname === '/tools') {
    return json(TOOLS.map(({ name, destructive, description }) => ({ name, destructive, description })));
  }
  const removeRoute = /^\/fleet\/([^/]+)$/.exec(pathname);
  if (method === 'DELETE' && removeRoute) {
    const id = decodeURIComponent(removeRoute[1]);
    state.fleet = state.fleet.filter((entry) => entry.id !== id);
    return { status: 204, body: null };
  }
  if (method === 'GET' && pathname === '/workspace') {
    return json({ id: 'journey-workspace-0001', name: 'Journey workspace', principals: 2, granted: [...state.workspace.granted], policy: state.workspace.policy });
  }
  if (method === 'POST' && pathname === '/workspace/policy') {
    const draft = bodyOf(request);
    if (draft.policy !== 'open' && draft.policy !== 'strict') return json({ error: 'invalid_policy' }, 400);
    state.workspace.policy = draft.policy;
    return json({ id: 'journey-workspace-0001', name: 'Journey workspace', principals: 2, granted: [...state.workspace.granted], policy: state.workspace.policy });
  }
  if (method === 'POST' && pathname === '/workspace/grants') {
    const draft = bodyOf(request);
    if (typeof draft.device_id !== 'string' || !/^[a-f0-9]{64}$/.test(draft.device_id)) {
      return json({ error: 'invalid_device_id' }, 400);
    }
    // A device the workspace does not know is refused, and the page must say so readably.
    if (draft.device_id === UNKNOWN_ID) return json({ error: 'workspace_grant_denied' }, 403);
    if (!state.workspace.granted.includes(draft.device_id)) state.workspace.granted.push(draft.device_id);
    return json({ id: 'journey-workspace-0001', name: 'Journey workspace', principals: 2, granted: [...state.workspace.granted], policy: state.workspace.policy });
  }
  if (method === 'POST' && pathname === '/workspace/grants/revoke') {
    const draft = bodyOf(request);
    if (typeof draft.device_id !== 'string' || !/^[a-f0-9]{64}$/.test(draft.device_id)) {
      return json({ error: 'invalid_device_id' }, 400);
    }
    // Removing an absent grant is a success, exactly as the console's own revoke is idempotent.
    state.workspace.granted = state.workspace.granted.filter((id) => id !== draft.device_id);
    return json({ id: 'journey-workspace-0001', name: 'Journey workspace', principals: 2, granted: [...state.workspace.granted], policy: state.workspace.policy });
  }
  if (method === 'GET' && pathname === '/tokens') return json([]);
  if (method === 'POST' && pathname === '/mcp') {
    const call = bodyOf(request)?.request?.params;
    return json(mcpReply(String(call?.name ?? ''), call?.arguments ?? {}));
  }
  return undefined;
}

// The page and the two routes that must be real HTTP answers (not Playwright stubs): the entry
// identity probe is an honest 404, and the activity stream stays open.
const ICON_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
  'base64'
);
const ICON_FILES = {
  '/favicon.ico': 'icon.png',
  '/assets/icon.png': 'icon.png',
  '/assets/icon-16.png': 'icon-16.png',
  '/assets/icon-32.png': 'icon-32.png'
};
const ICONS = new Map();
for (const [urlPath, file] of Object.entries(ICON_FILES)) {
  try {
    ICONS.set(urlPath, await readFile(path.resolve(WEB, '../assets', file)));
  } catch {
    ICONS.set(urlPath, ICON_PNG);
  }
}

const eventStreams = new Set();
const server = http.createServer((request, response) => {
  const url = new URL(request.url ?? '/', 'http://127.0.0.1');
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
  if (request.method === 'GET' && url.pathname === '/entry/identity') {
    response.writeHead(404, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
    response.end(JSON.stringify({ error: 'not_found' }));
    return;
  }
  if (request.method === 'GET' && url.pathname === '/events') {
    response.writeHead(200, {
      'content-type': 'text/event-stream; charset=utf-8',
      'cache-control': 'no-store',
      'x-accel-buffering': 'no'
    });
    response.write(`event: snapshot\ndata: ${JSON.stringify({ lines: [], running: [] })}\n\n`);
    eventStreams.add(response);
    const timer = setInterval(() => response.write(': ping\n\n'), 25_000);
    request.on('close', () => {
      eventStreams.delete(response);
      clearInterval(timer);
    });
    return;
  }
  response.writeHead(404, { 'content-type': 'text/plain' });
  response.end('not found');
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const base = `http://127.0.0.1:${server.address().port}`;
console.log(`destructive-journey: page at ${base} (fixture, not a device)`);

const context = await chromium.launchPersistentContext(path.join(profileRoot(), 'profile'), {
  executablePath: EXECUTABLE,
  headless: true,
  colorScheme: 'light',
  forcedColors: 'none',
  reducedMotion: 'no-preference',
  viewport: { width: 1280, height: 900 },
  ignoreDefaultArgs: ['--disable-dev-shm-usage'],
  timeout: 600_000
}).catch((error) => {
  server.close();
  throw error;
});
const page = context.pages()[0];
page.setDefaultTimeout(20_000);

const consoleErrors = [];
const networkErrors = [];
page.on('console', (message) => {
  if (message.type() !== 'error') return;
  consoleErrors.push({ text: message.text(), url: message.location()?.url ?? '' });
});
page.on('pageerror', (error) => consoleErrors.push({ text: `pageerror: ${error.message}`, url: '' }));
page.on('response', (response) => {
  if (response.status() >= 400) networkErrors.push({ status: response.status(), url: response.url() });
});
page.on('requestfailed', (request) => {
  networkErrors.push({ status: 0, url: request.url(), failure: request.failure()?.errorText ?? '' });
});

await page.route('**/*', async (route) => {
  const url = new URL(route.request().url());
  if (url.origin !== base) return route.continue();
  if (url.pathname === '/' || url.pathname === '/index.html' || ICONS.has(url.pathname)) return route.continue();
  if (url.pathname === '/events' || url.pathname === '/entry/identity') return route.continue();
  const reply = apiReply(route.request(), url);
  if (reply === undefined) {
    unhandled.push(`${route.request().method()} ${url.pathname}`);
    return route.fulfill({ status: 404, headers: { 'content-type': 'application/json; charset=utf-8' }, body: JSON.stringify({ error: 'no_fixture_route' }) });
  }
  const headers = { 'cache-control': 'no-store' };
  if (reply.status === 204) return route.fulfill({ status: 204, headers });
  return route.fulfill({
    status: reply.status,
    headers: { ...headers, 'content-type': 'application/json; charset=utf-8' },
    body: JSON.stringify(reply.body)
  });
});

// ---------------------------------------------------------------------------------------------
// The harness.
//
// A scenario records its own steps (each labelled with the selector it used), its expectation,
// what actually happened, the console/network errors that appeared while it ran, and one
// screenshot. A failed assertion throws; the scenario then records FAIL with the message and the
// run continues, because a later journey is not invalidated by an earlier failure.
// ---------------------------------------------------------------------------------------------

const results = [];
const log = (...parts) => console.log(...parts);
const findHttp = (method, matcher) => observed.http.filter((entry) => entry.method === method && matcher.test(entry.path));
const findMcp = (name) => observed.mcp.filter((entry) => entry.name === name);
const esc = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
// short_id in console-logic: the first 12 UTF-16 units, then an ellipsis when it cut.
const shortId = (id) => (id.length > 12 ? `${id.slice(0, 12)}\u2026` : id);

function expect(condition, message) {
  if (!condition) throw new Error(message);
}

/** Poll a fixture-side fact (a call that landed) when the UI has no durable state to wait on. */
async function waitUntil(predicate, what, timeout = 15_000) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    if (predicate()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`timed out waiting for ${what}`);
}

const EXCUSED_NETWORK = [/\/entry\/identity$/, /\/api\/panel\/bootstrap$/];
function relevantNetwork(entries) {
  return entries.filter((entry) => !EXCUSED_NETWORK.some((pattern) => pattern.test(new URL(entry.url).pathname)));
}
function relevantConsole(entries) {
  return entries.filter((entry) => {
    if (!/\b404\b/.test(entry.text) && !/\b403\b/.test(entry.text)) return true;
    return ![/\/entry\/identity/, /\/api\/panel\/bootstrap/, /\/workspace\/grants/].some((pattern) => pattern.test(entry.url));
  });
}

async function workspace(label) {
  const nav = page.getByRole('navigation', { name: 'Destinations', exact: true });
  if (!(await nav.isVisible())) await page.getByRole('button', { name: 'Navigation', exact: true }).click();
  await nav.getByRole('button', { name: label, exact: true }).click();
}

async function deviceTab(label) {
  await page.locator('nav.device-tabs').getByRole('button', { name: label, exact: true }).click();
}

/** Choose a machine from the Device page's picker, if the picker is what is showing. */
async function chooseMachine(name) {
  const picker = page.getByRole('heading', { name: 'Choose a machine', exact: true, level: 1 });
  if (await picker.count() && await picker.isVisible()) {
    await page.getByRole('button', { name: new RegExp(`^Open ${esc(name)}`) }).first().click();
  }
}

/** Land on the Device page with the journey machine selected, from wherever the last one left off. */
async function ensureDeviceWorkspace() {
  await workspace('Device');
  await chooseMachine(MAIN_NAME);
}

/** Switch the selected machine through the topbar's machine menu. */
async function switchMachine(name) {
  await page.locator('details.machine-menu > summary').click();
  await page.locator('.machine-pop > button').filter({ hasText: name }).first().click();
}

/**
 * The Device page's h1 is the destination (`Device`), not the selected machine: the machine is
 * named in the page's status line and in the topbar's machine menu. Wait until both agree on
 * `name`, so a switch that only repainted one of them cannot pass.
 */
async function deviceShowing(name) {
  await page.getByRole('heading', { name: 'Device', exact: true, level: 1 }).waitFor();
  await page.locator('.device-status-name').filter({ hasText: name }).waitFor();
  const shown = (await page.locator('.device-status-name').innerText()).trim();
  expect(shown === name, `the Device status line names ${JSON.stringify(shown)}, not ${name}`);
  const menu = await page.locator('details.machine-menu > summary').getAttribute('aria-label');
  expect(menu === `Machine: ${name}`, `the topbar machine menu is ${JSON.stringify(menu)}, not "Machine: ${name}"`);
}

async function screenshot(id, suffix = 'final') {
  const file = path.join(SHOTS, `${id}-${suffix}.png`);
  await page.screenshot({ path: file });
  return file;
}

/**
 * Open a row's action menu only when it is closed.
 *
 * A menu does not close itself after one of its actions: the confirm dialog opens over it and
 * the menu is still open when the dialog closes. Clicking its summary again would CLOSE it, and
 * the next action would then wait for a button inside a closed <details>. The details' own
 * `open` property is the honest state, for both RowMenu and the plugin list's native details.
 */
async function openMenu(summary) {
  if (!(await summary.evaluate((element) => element.parentElement?.open === true))) {
    await summary.click();
  }
}

async function runScenario(meta, body) {
  const consoleMark = consoleErrors.length;
  const networkMark = networkErrors.length;
  const scenario = {
    id: meta.id,
    title: meta.title,
    precondition: meta.precondition,
    expected: meta.expected,
    steps: [],
    actual: '',
    pass: false,
    pathSteps: 0,
    screenshot: '',
    shots: [],
    consoleErrors: [],
    networkErrors: [],
    findings: [],
    durationMs: 0
  };
  const started = Date.now();
  // `act` is a user action on the path; `check` asserts something without lengthening it.
  const act = (action, selector) => {
    scenario.steps.push({ kind: 'action', action, selector });
    scenario.pathSteps += 1;
    log(`  ${meta.id} · ${action}  [${selector}]`);
  };
  const check = (assertion, selector = '') => {
    scenario.steps.push({ kind: 'check', action: assertion, selector });
    log(`  ${meta.id} · check: ${assertion}`);
  };
  log(`\n=== ${meta.id} ${meta.title}`);
  try {
    scenario.actual = await body({ act, check, scenario });
    scenario.pass = true;
  } catch (error) {
    scenario.actual = `FAIL: ${error instanceof Error ? error.message : String(error)}`;
    log(`  ${meta.id} · ${scenario.actual}`);
  }
  scenario.consoleErrors = relevantConsole(consoleErrors.slice(consoleMark));
  // A refusal the scenario deliberately asked for (the unknown device's 403) is the state under
  // test: it is kept on the record as expected, not counted against the journey.
  const network = relevantNetwork(networkErrors.slice(networkMark));
  const expected = meta.expectedNetwork ?? [];
  const isExpected = (entry) => expected.some((pattern) => pattern.test(new URL(entry.url).pathname));
  scenario.networkErrors = network.filter((entry) => !isExpected(entry));
  scenario.expectedNetworkErrors = network.filter(isExpected);
  // An error that appeared during the scenario is evidence even when the assertions passed.
  if (scenario.pass && (scenario.consoleErrors.length || scenario.networkErrors.length)) {
    scenario.findings.push(`unexcused browser errors during the path: ${JSON.stringify({ console: scenario.consoleErrors, network: scenario.networkErrors })}`);
  }
  try {
    scenario.screenshot = await screenshot(meta.id);
    scenario.shots.push(scenario.screenshot);
  } catch (error) {
    scenario.findings.push(`screenshot failed: ${error.message}`);
  }
  // A failed path can leave a sheet or dialog open, and its scrim would block every later
  // journey. Escape is the same way out a person has; the failure itself is already recorded.
  try {
    if (await page.locator('.sheet-scrim, [role="dialog"]').count()) {
      await page.keyboard.press('Escape');
      await page.locator('.sheet-scrim, [role="dialog"]').first().waitFor({ state: 'hidden', timeout: 5_000 }).catch(() => {});
    }
  } catch {}
  scenario.durationMs = Date.now() - started;
  results.push(scenario);
  log(`  ${meta.id} · ${scenario.pass ? 'PASS' : 'FAIL'} · ${scenario.pathSteps} path steps · ${scenario.screenshot}`);
  return scenario;
}

// ---------------------------------------------------------------------------------------------
// Boot: sign in once, like a person would.
// ---------------------------------------------------------------------------------------------
await page.goto(base + '/', { waitUntil: 'domcontentloaded' });
await page.getByRole('heading', { name: 'Sign in to the console' }).waitFor({ timeout: 20_000 });
await page.getByLabel('Operator token').fill(TOKEN);
await page.getByRole('button', { name: 'Sign in' }).click();
await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: 20_000 });
log('destructive-journey: signed in');

// ---------------------------------------------------------------------------------------------
// 1. DM7 - ending a process.
//
// The kill is two confirmations deep (row menu, then a dialog that names pid AND process) and
// the page re-reads the list afterwards. The journey proves the cancel path sends nothing, the
// confirmed path says what ended and the table drops it, and a platform refusal is reported
// with the machine's reason instead of vanishing.
// ---------------------------------------------------------------------------------------------
await runScenario({
  id: 'DM7',
  title: 'Kill a process from the Machine tab',
  precondition: 'Signed in; DESKTOP-JOURNEY online; process list has killable 4242 nginx.exe and protected system pids',
  expected: 'Kill sits behind the row menu and a naming dialog; Cancel sends nothing; a confirmed kill reports the ended pid and the re-read table drops it; a refused kill names the pid and the machine reason'
}, async ({ act, check }) => {
  await workspace('Device');
  act('open Machine workspace', "rail button 'Device'");
  await chooseMachine(MAIN_NAME);
  await deviceTab('Machine');
  act('open the Machine tab', "device tabs button 'Machine'");
  await page.getByRole('heading', { name: 'Machine operations', exact: true, level: 2 }).waitFor();
  await page.locator('.system-table tbody tr td.system-pid').first().waitFor();
  check('the process table drew rows from system.process_list', '.system-table tbody tr');

  const protectedRow = page.locator('.system-table tbody tr').filter({ has: page.locator('td.system-pid', { hasText: /^0$/ }) });
  expect(await protectedRow.locator('.system-kill-cell').innerText() === 'Protected', 'pid 0 is not marked Protected');
  expect(await protectedRow.locator('summary').count() === 0, 'pid 0 still offers a row menu');
  check('a protected process says "Protected" and offers no menu', 'tr[pid=0] .system-kill-cell');

  const row = page.locator('.system-table tbody tr').filter({ has: page.locator('td.system-pid', { hasText: /^4242$/ }) });
  await openMenu(row.locator('summary[aria-label="Actions for PID 4242 (nginx.exe)"]'));
  act('open the row menu for PID 4242', "summary[aria-label='Actions for PID 4242 (nginx.exe)']");
  await row.getByRole('button', { name: 'Kill PID 4242', exact: true }).click();
  act('choose Kill PID 4242', "row menu button 'Kill PID 4242'");
  const killDialog = page.getByRole('dialog', { name: 'Kill PID 4242 (nginx.exe)?' });
  await killDialog.waitFor();
  const killDialogText = (await killDialog.innerText()).replace(/\s+/g, ' ');
  expect(killDialogText.includes('cannot be undone'), 'the kill dialog does not say it cannot be undone');
  expect(killDialogText.includes('PID 4242'), 'the kill dialog does not name the pid');
  expect(killDialogText.includes('nginx.exe'), 'the kill dialog does not name the process');
  check('the dialog names pid and process and says the act cannot be undone', "dialog 'Kill PID 4242 (nginx.exe)?'");

  await killDialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  act('cancel the first kill', "dialog button 'Cancel'");
  await killDialog.waitFor({ state: 'hidden' });
  expect(findMcp('system.process_kill').length === 0, 'Cancel still sent system.process_kill');
  check('Cancel sent nothing to the machine', 'system.process_kill calls = 0');

  await openMenu(row.locator('summary[aria-label="Actions for PID 4242 (nginx.exe)"]'));
  act('reopen the row menu', "summary[aria-label='Actions for PID 4242 (nginx.exe)']");
  await row.getByRole('button', { name: 'Kill PID 4242', exact: true }).click();
  act('choose Kill PID 4242 again', "row menu button 'Kill PID 4242'");
  await killDialog.waitFor();
  await killDialog.getByRole('button', { name: 'Kill PID 4242', exact: true }).click();
  act('confirm the kill', "dialog button 'Kill PID 4242'");
  await page.getByText('The machine ended PID 4242 (nginx.exe).', { exact: true }).waitFor();
  await page.waitForFunction(() => ![...document.querySelectorAll('.system-table td.system-pid')].some((cell) => cell.textContent.trim() === '4242'));
  check('the page reports the ended pid and the re-read table no longer lists it', '.system-kill + .system-table');
  const killCall = findMcp('system.process_kill').at(-1);
  expect(killCall?.args?.pid === 4242, `the machine was asked for ${JSON.stringify(killCall?.args)}`);
  expect(
    typeof killCall?.args?.txn === 'string' && state.work.txns.has(killCall.args.txn),
    `the kill did not ride the page's work transaction: ${JSON.stringify(killCall?.args)}`
  );

  const refusedRow = page.locator('.system-table tbody tr').filter({ has: page.locator('td.system-pid', { hasText: /^9001$/ }) });
  await openMenu(refusedRow.locator('summary[aria-label="Actions for PID 9001 (summrise-console.exe)"]'));
  act('open the row menu for PID 9001', "summary[aria-label='Actions for PID 9001 (summrise-console.exe)']");
  await refusedRow.getByRole('button', { name: 'Kill PID 9001', exact: true }).click();
  act('choose Kill PID 9001', "row menu button 'Kill PID 9001'");
  const refusedDialog = page.getByRole('dialog', { name: 'Kill PID 9001 (summrise-console.exe)?' });
  await refusedDialog.waitFor();
  await refusedDialog.getByRole('button', { name: 'Kill PID 9001', exact: true }).click();
  act('confirm the refused kill', "dialog button 'Kill PID 9001'");
  await page.getByText('The machine did not end PID 9001 (summrise-console.exe).', { exact: true }).waitFor();
  await page.getByText('Access is denied. The process is owned by another user.', { exact: false }).waitFor();
  check('a platform refusal names the pid and prints the machine reason', '.system-kill .error + ul.system-failures');
  return 'The row menu and dialog gated the kill; Cancel sent no call; the confirmed kill was reported and the table re-read without 4242; the refused kill printed its pid and reason.';
});

// ---------------------------------------------------------------------------------------------
// 2. MA11 - removing a machine.
//
// DeviceCard's row menu opens App's confirm modal. The journey removes the machine that is
// SELECTED, so it can also prove the selection does not survive its machine: the Device page
// must fall back to the picker, and the fleet list, machine menu and picker must all agree.
// ---------------------------------------------------------------------------------------------
await runScenario({
  id: 'MA11',
  title: 'Remove a machine from the fleet',
  precondition: 'Signed in; fleet has DESKTOP-JOURNEY and DESKTOP-SECOND; DESKTOP-JOURNEY selected',
  expected: 'Remove is behind the row menu and a modal that says the channel closes now and the app can be enrolled again; Cancel keeps the row; Remove deletes it, drops the selection and every list agrees without a reload'
}, async ({ act, check }) => {
  await workspace('Device');
  act('open the Machine workspace', "rail button 'Device'");
  await chooseMachine(MAIN_NAME);
  await switchMachine(SECOND_NAME);
  act('select DESKTOP-SECOND from the machine menu', "details.machine-menu > summary, then '.machine-pop > button'");
  await deviceShowing(SECOND_NAME);
  check('the Device page, status line and machine menu name DESKTOP-SECOND as the selected machine', '.device-status-name + details.machine-menu > summary');

  await workspace('Machines');
  act('open the Machines page', "rail button 'Machines'");
  await page.getByRole('heading', { name: 'Machines', exact: true, level: 1 }).waitFor();
  const secondRow = page.locator('tr').filter({ hasText: SECOND_NAME }).first();
  await openMenu(secondRow.locator('summary[aria-label="More actions for ' + SECOND_NAME + '"]'));
  act('open the row menu for DESKTOP-SECOND', `summary[aria-label='More actions for ${SECOND_NAME}']`);
  await secondRow.getByRole('button', { name: 'Remove', exact: true }).click();
  act('choose Remove', "row menu button 'Remove'");
  const removeDialog = page.getByRole('dialog', { name: `Remove ${SECOND_NAME}?` });
  await removeDialog.waitFor();
  const removeText = (await removeDialog.innerText()).replace(/\s+/g, ' ');
  expect(removeText.includes('channel closes now'), 'the remove dialog does not say the channel closes now');
  expect(removeText.includes('cannot reconnect'), 'the remove dialog does not say it cannot reconnect');
  expect(removeText.includes('enrolled again'), 'the remove dialog does not say it can be enrolled again');
  check('the modal names the machine and the consequence; the app is not the thing removed', "dialog 'Remove DESKTOP-SECOND?'");

  await removeDialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  act('cancel the removal', "dialog button 'Cancel'");
  await removeDialog.waitFor({ state: 'hidden' });
  expect(findHttp('DELETE', /^\/fleet\/[^/]+$/).length === 0, 'Cancel still sent DELETE /fleet/:id');
  expect(await secondRow.count() === 1, 'the cancelled removal dropped the row anyway');
  check('Cancel kept the row and sent no DELETE', '.fleet row for DESKTOP-SECOND');

  await openMenu(secondRow.locator('summary[aria-label="More actions for ' + SECOND_NAME + '"]'));
  act('reopen the row menu', `summary[aria-label='More actions for ${SECOND_NAME}']`);
  await secondRow.getByRole('button', { name: 'Remove', exact: true }).click();
  act('choose Remove again', "row menu button 'Remove'");
  await removeDialog.waitFor();
  await removeDialog.getByRole('button', { name: 'Remove', exact: true }).click();
  act('confirm the removal', "dialog button 'Remove'");
  await page.getByText(`${SECOND_NAME} was removed; its channel closed.`).waitFor();
  await page.waitForFunction((name) => ![...document.querySelectorAll('main')].some((main) => main.innerText.includes(name)), SECOND_NAME);
  expect(findHttp('DELETE', /^\/fleet\/[^/]+$/).length === 1, `sent ${findHttp('DELETE', /^\/fleet\/[^/]+$/).length} DELETEs`);
  check('the row and the notice leave no stale DESKTOP-SECOND in the page, without a reload', 'main text');

  // The selection did not survive its machine: Device must ask again.
  await workspace('Device');
  act('return to the Machine workspace after removing its selected machine', "rail button 'Device'");
  const picker = page.getByRole('heading', { name: 'Choose a machine', exact: true, level: 1 });
  await picker.waitFor();
  expect(!(await page.locator('nav.device-tabs').count()), 'the tab strip survived the removed selection');
  await page.locator('details.machine-menu > summary').click();
  expect(await page.locator('.machine-pop > button').filter({ hasText: SECOND_NAME }).count() === 0, 'the machine menu still offers the removed machine');
  await page.keyboard.press('Escape');
  check('selection cleared: the picker is the page and the machine menu no longer offers it', 'h1 Choose a machine');

  await page.getByRole('button', { name: new RegExp(`^Open ${esc(MAIN_NAME)}`) }).first().click();
  act('reopen DESKTOP-JOURNEY', `picker button 'Open ${MAIN_NAME}'`);
  await deviceShowing(MAIN_NAME);
  return 'Cancel kept the row and sent no DELETE. The confirmed removal deleted the machine, showed the notice, cleared the selection (picker, no tab strip) and the machine menu stopped offering it - all without a reload.';
});

// ---------------------------------------------------------------------------------------------
// 3. DF11 - saving a file.
//
// The editor is the only surface that REPLACES a whole file. The journey proves the dirty
// state is honest, Save writes exactly the draft, the note and listing update, a device refusal
// is a readable error that keeps the draft, and Close asks before discarding.
// ---------------------------------------------------------------------------------------------
await runScenario({
  id: 'DF11',
  title: 'Edit and save a file',
  precondition: 'Signed in; DESKTOP-JOURNEY selected; workspace root lists notes.txt and locked.txt',
  expected: 'Save is disabled while clean and enabled when dirty; a save reports bytes and re-reads the listing; a refused write keeps the draft and keeps the machine reason on its refusal line; Close asks before discarding'
}, async ({ act, check }) => {
  await ensureDeviceWorkspace();
  act('open the Machine workspace with DESKTOP-JOURNEY', "rail button 'Device'");
  await deviceTab('Files');
  act('open the Files tab', "device tabs button 'Files'");
  await page.getByRole('heading', { name: 'Files', exact: true, level: 2 }).waitFor();
  await page.locator('ul.files-list').waitFor();
  check('the listing drew the fixture entries', 'ul.files-list');

  await page.locator('ul.files-list button.files-name', { hasText: 'notes.txt' }).click();
  act('open notes.txt', "files list button 'notes.txt'");
  const editor = page.locator('#files-editor');
  await editor.waitFor();
  // The page states the dirty side in words and the clean side by drawing no note: a clean open
  // shows no "Unsaved changes." and leaves Save disabled.
  expect(await page.getByText('Unsaved changes.', { exact: true }).count() === 0, 'a freshly opened file is reported dirty');
  const saveButton = page.getByRole('button', { name: 'Save', exact: true });
  expect(await saveButton.isDisabled(), 'Save is enabled on a clean file');
  check('a clean file draws no unsaved note and Save is disabled', '#files-editor + Save');

  const draft = 'first line\nsecond line\nedited by the destructive journey\n';
  await editor.fill(draft);
  act('edit the file', '#files-editor fill');
  expect(await page.getByText('Unsaved changes.', { exact: true }).count() === 1, 'an edited file is not reported dirty');
  expect(!(await saveButton.isDisabled()), 'Save is disabled on a dirty file');
  check('the dirty sentence flips and Save enables', '.files-viewer header');

  await saveButton.click();
  act('press Save', "button 'Save'");
  await page.getByText(/^Saved \/notes\.txt \(.+\)\.$/).waitFor();
  await page.getByText('Unsaved changes.', { exact: true }).waitFor({ state: 'detached' });
  expect(await saveButton.isDisabled(), 'Save stayed enabled after the file was saved');
  const write = findMcp('files.write').at(-1);
  expect(write?.args?.path === 'notes.txt', `the write went to ${write?.args?.path}`);
  expect(write?.args?.content === draft, 'the write did not carry the draft');
  expect(
    typeof write?.args?.txn === 'string' && state.work.txns.has(write.args.txn),
    `the write did not ride the page's work transaction: ${JSON.stringify(write?.args)}`
  );
  expect(state.files.get('notes.txt') === draft, 'the fixture did not receive the draft');
  check('the note names the file and bytes; the stored bytes are the draft', '.files-viewer header + action note');

  await page.locator('ul.files-list button.files-name', { hasText: 'locked.txt' }).click();
  act('open locked.txt', "files list button 'locked.txt'");
  await editor.waitFor();
  await editor.fill('a draft the device will refuse\n');
  act('edit locked.txt', '#files-editor fill');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  act('press Save on the read-only file', "button 'Save'");
  const refusal = page.getByRole('alert').filter({ hasText: 'The file /locked.txt could not be saved' });
  await refusal.waitFor();
  const refusalText = await refusal.innerText();
  const refusalTitle = (await refusal.getAttribute('title')) ?? '';
  expect(refusalText.includes('/locked.txt'), `the refusal sentence lost the file: ${refusalText}`);
  expect(refusalText.includes('Your draft is still here'), `the refusal does not say the draft survived: ${refusalText}`);
  expect(refusalTitle.includes('read-only'), `the refusal line lost the machine's reason: ${JSON.stringify(refusalTitle)}`);
  expect(await editor.inputValue() === 'a draft the device will refuse\n', 'the refused save dropped the draft');
  check('the refusal names the file, titles the machine reason and keeps the draft', '.files-editor-area .error[role=alert]');

  await page.getByRole('button', { name: 'Close', exact: true }).click();
  act('press Close with a dirty draft', "button 'Close'");
  const discard = page.getByRole('dialog', { name: 'Discard unsaved changes?' });
  await discard.waitFor();
  await discard.getByRole('button', { name: 'Cancel', exact: true }).click();
  act('cancel the discard', "dialog button 'Cancel'");
  await discard.waitFor({ state: 'hidden' });
  expect(await editor.count() === 1, 'Cancel closed the draft anyway');
  await page.getByRole('button', { name: 'Close', exact: true }).click();
  act('press Close again', "button 'Close'");
  await discard.waitFor();
  await discard.getByRole('button', { name: 'Discard changes', exact: true }).click();
  act('discard the draft', "dialog button 'Discard changes'");
  await editor.waitFor({ state: 'detached' });
  expect(state.files.get('locked.txt') === 'the console may not write this\n', 'the discard wrote the file anyway');
  check('Discard closes the editor and wrote nothing', '#files-editor detached');
  return 'Clean/dirty states were honest; Save wrote the exact draft and updated the note; the read-only refusal named the file and carried the machine reason in its title while keeping the draft; Close asked, Cancel kept it, Discard wrote nothing.';
});

// ---------------------------------------------------------------------------------------------
// 4. DTL12 - the plugin lifecycle: Add -> Logs -> Restart -> Remove.
// ---------------------------------------------------------------------------------------------
await runScenario({
  id: 'DTL12',
  title: 'Plugin lifecycle: add, logs, restart, remove',
  precondition: 'Signed in; DESKTOP-JOURNEY selected; tool list advertises plugins.*; no plugins installed',
  expected: 'Add inspects the manifest before enabling "Add and run"; the list shows the new plugin; Logs opens its lines; Restart is confirmed by a reloaded state; Remove asks first and empties the list again'
}, async ({ act, check }) => {
  await ensureDeviceWorkspace();
  act('open the Machine workspace with DESKTOP-JOURNEY', "rail button 'Device'");
  await deviceTab('Tools');
  act('open the Tools tab', "device tabs button 'Tools'");
  await page.getByRole('heading', { name: 'Plugins', exact: true, level: 3 }).waitFor();
  await page.getByText('No plugins yet. Add one when a built-in cannot do the job.').waitFor();
  check('the empty plugin list is the honest zero', '.tools-plugins .empty-state');

  await page.locator('.tools-plugins').getByRole('button', { name: 'Add plugin', exact: true }).click();
  act('choose Add plugin', "button 'Add plugin'");
  const addSheet = page.getByRole('dialog', { name: 'Add plugin' });
  await addSheet.waitFor();
  const addButton = addSheet.getByRole('button', { name: 'Add and run', exact: true });
  expect(await addButton.isDisabled(), 'Add and run is enabled before a manifest was read');
  await addSheet.locator('#plugin-path').fill('/opt/plugins/hello');
  await addSheet.locator('#plugin-path').blur();
  act('paste the plugin directory', "#plugin-path fill + blur");
  await addSheet.getByText('hello · v1.0.0 · runs with this machine\'s privileges').waitFor();
  // The sheet re-reads the manifest after the typing pause as well as on blur, and a read in
  // flight disables the commit. Wait for the second read to settle so the click cannot land in it.
  await page.waitForTimeout(500);
  await addSheet.getByText('hello · v1.0.0 · runs with this machine\'s privileges').waitFor();
  expect(!(await addButton.isDisabled()), 'Add and run stayed disabled after a valid manifest');
  check('the manifest was inspected before the commit could be pressed', '.plugin-valid');
  await addButton.click();
  act('press Add and run', "sheet button 'Add and run'");
  await page.getByText('Hello added with 2 tools.').waitFor();
  await page.locator('.plugin-row').filter({ hasText: 'Hello' }).waitFor();
  check('the new plugin is in the list and the notice names its tools', '.plugin-row');
  // Inspect may run twice by design: the add sheet re-reads after the typing pause and again on
  // blur. What matters is that it ran before the commit, not how many keystrokes coalesced.
  expect(findMcp('plugins.inspect').length >= 1, 'the manifest was never inspected before add');
  const firstInspect = observed.mcp.findIndex((entry) => entry.name === 'plugins.inspect');
  const firstAdd = observed.mcp.findIndex((entry) => entry.name === 'plugins.add');
  expect(firstInspect >= 0 && firstInspect < firstAdd, 'plugins.add ran before plugins.inspect');
  expect(findMcp('plugins.add').length === 1, `add ran ${findMcp('plugins.add').length} times`);
  const addCall = findMcp('plugins.add').at(-1);
  expect(
    typeof addCall?.args?.txn === 'string' && state.work.txns.has(addCall.args.txn),
    `plugins.add did not ride the page's work transaction: ${JSON.stringify(addCall?.args)}`
  );

  const pluginRow = page.locator('.plugin-row').filter({ hasText: 'Hello' }).first();
  await openMenu(pluginRow.locator('summary[aria-label="Actions for Hello"]'));
  act('open the plugin row menu', "summary[aria-label='Actions for Hello']");
  await pluginRow.getByRole('button', { name: 'Logs', exact: true }).click();
  act('choose Logs', "row menu button 'Logs'");
  const logsSheet = page.getByRole('dialog', { name: 'Logs · Hello' });
  await logsSheet.waitFor();
  await logsSheet.getByText('hello: started').waitFor();
  check('the logs sheet drew the plugin lines', "dialog 'Logs · Hello'");
  await logsSheet.getByRole('button', { name: 'Close', exact: true }).click();
  act('close the logs sheet', "sheet button 'Close'");
  await logsSheet.waitFor({ state: 'hidden' });

  await openMenu(pluginRow.locator('summary[aria-label="Actions for Hello"]'));
  act('reopen the plugin row menu', "summary[aria-label='Actions for Hello']");
  await pluginRow.getByRole('button', { name: 'Restart', exact: true }).click();
  act('choose Restart', "row menu button 'Restart'");
  // The busy label can come and go inside one paint, so the landed call is the durable fact.
  await waitUntil(() => findMcp('plugins.restart').length === 1, 'plugins.restart');
  await page.locator('.plugin-row').filter({ hasText: 'Hello' }).waitFor();
  check('the restart call landed once and the row settled again', '.plugin-row');

  await openMenu(pluginRow.locator('summary[aria-label="Actions for Hello"]'));
  act('open the row menu for the removal', "summary[aria-label='Actions for Hello']");
  await pluginRow.getByRole('button', { name: 'Remove', exact: true }).click();
  act('choose Remove', "row menu button 'Remove'");
  const removeSheet = page.getByRole('dialog', { name: 'Remove Hello?' });
  await removeSheet.waitFor();
  const removeText = (await removeSheet.innerText()).replace(/\s+/g, ' ');
  expect(removeText.includes('Calls to Hello\'s tools will fail'), 'the remove sheet does not say the tools stop working');
  expect(removeText.includes('source directory stays where it is'), 'the remove sheet does not say the source stays');
  await removeSheet.getByRole('button', { name: 'Cancel', exact: true }).click();
  act('cancel the removal', "sheet button 'Cancel'");
  await removeSheet.waitFor({ state: 'hidden' });
  expect(findMcp('plugins.remove').length === 0, 'Cancel still removed the plugin');
  check('Cancel sent no plugins.remove', 'plugins.remove calls = 0');

  await openMenu(pluginRow.locator('summary[aria-label="Actions for Hello"]'));
  act('reopen the row menu', "summary[aria-label='Actions for Hello']");
  await pluginRow.getByRole('button', { name: 'Remove', exact: true }).click();
  act('choose Remove again', "row menu button 'Remove'");
  await removeSheet.waitFor();
  await removeSheet.getByRole('button', { name: 'Remove', exact: true }).click();
  act('confirm the removal', "sheet button 'Remove'");
  await page.getByText('Hello removed. Its tools are gone from this machine.').waitFor();
  await page.getByText('No plugins yet. Add one when a built-in cannot do the job.').waitFor();
  expect(findMcp('plugins.remove').length === 1, `remove ran ${findMcp('plugins.remove').length} times`);
  check('the list is empty again and the notice says what was lost', '.tools-plugins .empty-state');
  return 'The manifest was inspected before Add was enabled; add, logs, restart and remove each landed exactly once; Cancel sent nothing; the list and notices tracked every state.';
});

// ---------------------------------------------------------------------------------------------
// 5. DM18 + DM19 - the workspace policy and a device authorization.
// ---------------------------------------------------------------------------------------------
await runScenario({
  id: 'DM18+DM19',
  title: 'Workspace policy switch, device grant and its revoke',
  expectedNetwork: [/\/workspace\/grants$/, /\/workspace\/grants\/revoke$/],
  precondition: 'Signed in; Access page; workspace policy open, no devices granted',
  expected: 'A policy switch asks first and Cancel keeps the old policy; confirming updates the header chip and facts; allowing a 64-hex id adds it to the allowed list; a malformed id cannot be submitted; an unknown device is refused with a readable code; the allowed row can be revoked behind an in-row confirm whose Cancel sends nothing and whose confirm removes the row and says so'
}, async ({ act, check, scenario }) => {
  await workspace('Access');
  act('open the Access page', "rail button 'Access'");
  await page.getByRole('heading', { name: 'Workspace access', exact: true, level: 2 }).waitFor();
  // The policy in force is the page-head status chip, reported from the workspace read; the facts
  // panel restates it. Both must answer before the switch is pressed.
  const policyChip = page.locator('.access-page .page-status .chip');
  await policyChip.waitFor();
  expect((await policyChip.innerText()).trim() === 'Open', 'the initial policy chip is not Open');
  expect((await page.locator('.workspace-facts').innerText()).replace(/\s+/g, ' ').includes('Current setting Open'),
    'the facts do not state the open policy');
  check('the workspace read answered with the open policy', '.access-page .page-status .chip + .workspace-facts');

  await page.getByRole('group', { name: 'Workspace policy' }).getByRole('button', { name: 'Strict', exact: true }).click();
  act('choose Strict', "group 'Workspace policy' button 'Strict'");
  const switchNotice = page.locator('.workspace-admin .notice').filter({ hasText: 'Switch to Strict?' });
  await switchNotice.waitFor();
  expect((await switchNotice.innerText()).includes('Only the machines you allow below are reachable'), 'the notice does not say what Strict does');
  await switchNotice.getByRole('button', { name: 'Cancel', exact: true }).click();
  act('cancel the switch', "notice button 'Cancel'");
  await switchNotice.waitFor({ state: 'hidden' });
  expect((await policyChip.innerText()).trim() === 'Open', 'Cancel changed the policy chip');
  expect(findHttp('POST', /^\/workspace\/policy$/).length === 0, 'Cancel still sent POST /workspace/policy');
  check('Cancel kept the open policy', '.access-page .page-status .chip');

  await page.getByRole('group', { name: 'Workspace policy' }).getByRole('button', { name: 'Strict', exact: true }).click();
  act('choose Strict again', "group 'Workspace policy' button 'Strict'");
  await switchNotice.getByRole('button', { name: 'Confirm switch', exact: true }).click();
  act('confirm the switch', "notice button 'Confirm switch'");
  await page.getByText('The workspace policy is now Strict.').waitFor();
  await page.locator('.access-page .page-status .chip', { hasText: 'Strict' }).waitFor();
  expect((await policyChip.innerText()).trim() === 'Strict', 'the chip did not follow the confirmed policy');
  expect((await page.locator('.workspace-facts').innerText()).replace(/\s+/g, ' ').includes('Current setting Strict'),
    'the facts did not follow the confirmed policy');
  check('the chip, the facts and the notice all say Strict', '.access-page .page-status .chip + .workspace-facts');

  // The page's one primary action opens the allow form; the empty list's full-width button is the
  // same disclosure. Use the heading's primary, as an operator would from the top of the page.
  await page.locator('.access-page .page-actions').getByRole('button', { name: 'Allow a machine', exact: true }).click();
  act('open the allow form from the Access primary', "header primary button 'Allow a machine'");
  const allowInput = page.getByLabel('Allow a machine', { exact: true });
  await allowInput.waitFor();
  await allowInput.fill(MAIN_ID);
  act('paste a device id', "input 'Allow a machine' fill");
  const allowButton = page.getByRole('button', { name: 'Allow', exact: true });
  await allowButton.click();
  act('press Allow', "button 'Allow'");
  await page.getByText(`Allowed ${shortId(MAIN_ID)}.`).waitFor();
  await page.locator('.workspace-granted li').filter({ hasText: shortId(MAIN_ID) }).waitFor();
  check('the allowed list drew the machine and the notice names it', '.workspace-granted');

  await allowInput.fill('xyz');
  act('type a malformed id', "input 'Allow a machine' fill 'xyz'");
  expect(await allowButton.isDisabled(), 'a malformed id can still be submitted');
  expect((await page.locator('.workspace-grant-form .hint').innerText()).includes('(3/64)'), 'the hint does not count the typed length');
  check('a malformed id disables the commit and the hint counts 3/64', '.workspace-grant-form .hint');

  await allowInput.fill(UNKNOWN_ID);
  act('paste an unknown device id', "input 'Allow a machine' fill");
  await allowButton.click();
  act('press Allow on the unknown device', "button 'Allow'");
  const refusal = page.locator('.workspace-admin .error[role=alert]').filter({ hasText: 'Could not allow the machine' });
  await refusal.waitFor();
  const refusalText = await refusal.innerText();
  const refusalCode = await refusal.getAttribute('title');
  expect(refusalText.includes('Try again, or ask an owner for access'), `the refusal lost its sentence: ${refusalText}`);
  expect(refusalCode === 'workspace_grant_denied', `the refusal lost its code: ${JSON.stringify(refusalCode)}`);
  expect(await page.locator('.workspace-granted li').count() === 1, 'the refused allow changed the allowed list');
  expect(state.workspace.granted.length === 1 && state.workspace.granted[0] === MAIN_ID, 'the fixture recorded a grant the refusal should not have made');
  check('the refusal titles the stable code and the list is unchanged', '.workspace-admin .error');

  // DM19's clean-up half: the allowed row carries a Revoke button that asks in the row. Cancel
  // sends nothing and keeps the row; the confirmed revoke sends the canonical id once, removes the
  // row and reports which device it was.
  const grantedRow = page.locator('.workspace-granted li').filter({ hasText: shortId(MAIN_ID) });
  const revokeTrigger = grantedRow.getByRole('button', { name: `Revoke grant for ${MAIN_NAME}`, exact: true });
  await revokeTrigger.click();
  act('open the row revoke question', `granted row button 'Revoke grant for ${MAIN_NAME}'`);
  const revokeQuestion = grantedRow.locator('.notice');
  await revokeQuestion.waitFor();
  const questionText = (await revokeQuestion.innerText()).replace(/\s+/g, ' ');
  expect(questionText.includes("Revoke this device's grant?"), 'the row did not ask before revoking');
  expect(
    questionText.includes(`Under Strict, ${MAIN_NAME} is refused on its next request`),
    'the revoke question does not state the Strict consequence'
  );
  expect(
    questionText.includes('A grant already issued stays valid until it expires'),
    'the revoke question does not say an issued grant stays valid until it expires'
  );
  expect((await revokeTrigger.getAttribute('aria-expanded')) === 'true', 'the revoke trigger did not report its question open');
  check('the question sits in the row, names the device and its Strict consequence, and the trigger says expanded', '.workspace-granted li .notice');

  // The armed question and its row buttons are the widest thing this control draws: at the four
  // design widths the control must not overflow its own box and the buttons must stay in the
  // viewport. The pictures are kept for a person to look at (M-3 in the review).
  for (const size of [
    { width: 1280, height: 900 },
    { width: 800, height: 900 },
    { width: 390, height: 844 },
    { width: 360, height: 844 }
  ]) {
    await page.setViewportSize(size);
    await revokeQuestion.scrollIntoViewIfNeeded();
    await page.waitForTimeout(150);
    const overflow = await page.evaluate(() => {
      const admin = document.querySelector('.workspace-admin');
      const row = document.querySelector('.workspace-granted li');
      const doc = document.documentElement;
      const buttons = [...document.querySelectorAll('.workspace-granted li button')];
      const rightmost = Math.max(...buttons.map((button) => button.getBoundingClientRect().right), 0);
      return {
        page: doc.scrollWidth - doc.clientWidth,
        admin: admin ? admin.scrollWidth - admin.clientWidth : 0,
        row: row ? row.scrollWidth - row.clientWidth : 0,
        buttonRight: rightmost - window.innerWidth
      };
    });
    expect(overflow.page <= 1, `Access scrolls sideways at ${size.width}: ${overflow.page} px`);
    expect(overflow.admin <= 1, `the workspace control overflows at ${size.width}: ${overflow.admin} px`);
    expect(overflow.row <= 1, `the armed revoke row overflows at ${size.width}: ${overflow.row} px`);
    expect(overflow.buttonRight <= 1, `an armed revoke button sits past the viewport at ${size.width}: ${overflow.buttonRight} px`);
    scenario.shots.push(await screenshot('DM18+DM19', `armed-${size.width}`));
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  await revokeQuestion.scrollIntoViewIfNeeded();
  await page.waitForTimeout(150);
  check('the armed revoke row and its buttons fit at 1280, 800, 390 and 360', '.workspace-granted li .notice');

  await revokeQuestion.getByRole('button', { name: 'Cancel', exact: true }).click();
  act('cancel the row revoke', "row question button 'Cancel'");
  await revokeQuestion.waitFor({ state: 'hidden' });
  expect(findHttp('POST', /\/workspace\/grants\/revoke$/).length === 0, 'Cancel still sent POST /workspace/grants/revoke');
  expect((await page.locator('.workspace-granted li').count()) === 1, 'Cancel removed the granted row');
  expect((await revokeTrigger.getAttribute('aria-expanded')) === 'false', 'the revoke trigger stayed expanded after Cancel');
  await page.waitForFunction(
    (name) => document.activeElement?.getAttribute('aria-label') === name,
    `Revoke grant for ${MAIN_NAME}`
  );
  check('Cancel sent no revoke, kept the row, and returned focus to the row trigger', '.workspace-granted li');

  await revokeTrigger.click();
  act('open the row revoke question again', `granted row button 'Revoke grant for ${MAIN_NAME}'`);
  await revokeQuestion.waitFor();
  await revokeQuestion.getByRole('button', { name: 'Revoke grant', exact: true }).click();
  act('confirm the revoke', "row question button 'Revoke grant'");
  await page.getByText(`Revoked ${shortId(MAIN_ID)}.`, { exact: true }).waitFor();
  await grantedRow.waitFor({ state: 'detached' });
  const revokeCalls = findHttp('POST', /\/workspace\/grants\/revoke$/);
  expect(revokeCalls.length === 1, `revoke ran ${revokeCalls.length} times`);
  expect(revokeCalls[0]?.body?.device_id === MAIN_ID, `the revoke asked for ${JSON.stringify(revokeCalls[0]?.body)}`);
  expect((await page.locator('.workspace-granted li').count()) === 0, 'the revoked row did not disappear');
  expect(await page.getByText(/No machines allowed yet/).isVisible(), 'the empty allowed list did not say so');
  await page.waitForFunction(
    (text) => document.activeElement?.textContent?.trim() === text,
    `Revoked ${shortId(MAIN_ID)}.`
  );
  check('the confirmed revoke removed the row, named the device, and handed focus to the notice', '.workspace-granted');
  return 'The switch asked before changing and Cancel kept Open; confirming moved the chip, facts and notice to Strict; the allow form added the device; a malformed id was unsubmittable; the unknown device was refused with workspace_grant_denied (titled on the refusal line) and no list change; the allowed row revoke asked in place, Cancel sent nothing and returned focus, and confirming sent the canonical id once, removed the row and reported it.';
});

// ---------------------------------------------------------------------------------------------
// 6. DM2 - restarting the app. LAST: a real restart ends every terminal, browser tab and run.
// ---------------------------------------------------------------------------------------------
await runScenario({
  id: 'DM2',
  title: 'Restart the app',
  precondition: 'Signed in; DESKTOP-JOURNEY selected; Machine tab',
  expected: 'Restart is behind a dialog that names what ends; Cancel sends nothing; confirming reports the restart and disables a second attempt (the launcher allows three consecutive restarts)'
}, async ({ act, check }) => {
  await workspace('Device');
  act('return to the Machine workspace', "rail button 'Device'");
  await chooseMachine(MAIN_NAME);
  await deviceTab('Machine');
  act('open the Machine tab', "device tabs button 'Machine'");
  await page.getByRole('heading', { name: 'Machine operations', exact: true, level: 2 }).waitFor();
  const restartButton = page.locator('.machine-app').getByRole('button', { name: 'Restart app', exact: true });
  await restartButton.click();
  act('press Restart app', "button 'Restart app'");
  const restartDialog = page.getByRole('dialog', { name: 'Restart the Summrise app?' });
  await restartDialog.waitFor();
  const restartText = (await restartDialog.innerText()).replace(/\s+/g, ' ');
  expect(restartText.includes('Every open terminal, browser tab and run on this machine ends'), 'the dialog does not say what ends');
  expect(restartText.includes('three consecutive restarts'), 'the dialog does not warn about the launcher budget');
  check('the dialog names what ends and the launcher budget', "dialog 'Restart the Summrise app?'");
  await restartDialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  act('cancel the restart', "dialog button 'Cancel'");
  await restartDialog.waitFor({ state: 'hidden' });
  expect(findMcp('host.restart').length === 0, 'Cancel still sent host.restart');
  check('Cancel sent no host.restart', 'host.restart calls = 0');

  await restartButton.click();
  act('press Restart app again', "button 'Restart app'");
  await restartDialog.waitFor();
  await restartDialog.getByRole('button', { name: 'Restart app', exact: true }).click();
  act('confirm the restart', "dialog button 'Restart app'");
  await page.getByText('The app is restarting through its launcher. It will reconnect in a few seconds; terminals, browser tabs and runs on this machine ended.', { exact: true }).waitFor();
  await page.getByText('This page will not offer another restart: reload it once the machine reconnects.', { exact: true }).waitFor();
  expect(findMcp('host.restart').length === 1, `the restart call ran ${findMcp('host.restart').length} times`);
  const restartCall = findMcp('host.restart').at(-1);
  expect(
    typeof restartCall?.args?.txn === 'string' && state.work.txns.has(restartCall.args.txn),
    `host.restart did not ride the page's work transaction: ${JSON.stringify(restartCall?.args)}`
  );
  expect(await restartButton.isDisabled(), 'the page still offers a second restart');
  check('the page reports the restart and refuses a second one until a reload', '.machine-app');
  return 'The dialog stated the consequences and the launcher budget; Cancel sent nothing; the confirmed restart was reported once and the button is disabled afterwards.';
});

// ---------------------------------------------------------------------------------------------
// The record.
// ---------------------------------------------------------------------------------------------
const summary = {
  html: DIST_INDEX,
  htmlSha256,
  base,
  at: new Date().toISOString(),
  passed: results.filter((entry) => entry.pass).length,
  failed: results.filter((entry) => !entry.pass).length,
  unhandled,
  results
};
await writeFile(RESULT_FILE, JSON.stringify(summary, null, 2) + '\n');

log('\n=== summary');
for (const entry of results) {
  log(`${entry.pass ? 'PASS' : 'FAIL'}  ${entry.id.padEnd(9)} ${entry.pathSteps} steps  ${entry.title}`);
}
if (unhandled.length) log(`unhandled fixture requests: ${[...new Set(unhandled)].join(', ')}`);
log(`result: ${RESULT_FILE}`);
log(`screenshots: ${SHOTS}`);

await context.close();
server.close();
process.exit(summary.failed === 0 && unhandled.length === 0 ? 0 : 1);
