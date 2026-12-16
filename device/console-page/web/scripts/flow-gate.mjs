#!/usr/bin/env node
// THE THREE-STEP RULE IS WALKED, NOT ARGUED (docs/PRODUCT.md design rule 13).
//
//   npm run gate:flow                  # the gate: red when a common task is over budget
//   npm run gate:flow -- --report-only  # CI while the named failures wait for their redesign
//
// Seven common tasks, each walked from the destination the audit measured, by real trusted
// browser events, counting only what a person did: a click, a submit, a choice. Typing is not a
// step; submitting is. A sheet is the step that opened it. A jump to another destination is the
// step that caused it. Every task also asserts its RESULT (the copied configuration, the terminal
// marker, the open inspector...) because a step count with no result is a walk to nowhere.
//
// WHAT THIS GATE IS NOT: the page's behaviour gate. `scripts/browser-gate.mjs` owns that (paint,
// accessibility, the full fixture). This script has a slim fixture: one machine, one audit window,
// one token, an ECHO terminal. No real pty and no native capture run here; the header of the JSON
// says so, like browser-gate's.
//
// THE TABLE IS THE CONTRACT (scripts/flow-gate.mjs, `TASKS`). A change to TASKS, DEFAULT_BUDGET,
// MAX_BUDGET, REQUIRED_TASKS or a success predicate is a change to the product contract and needs
// the Lead's review. The budget is never raised to make a run green, and a path is never
// lengthened to match a slow product.
//
// HOW THE GATE RESISTS BEING TURNED GREEN BY EDITING THE GATE:
//   - MAX_BUDGET = 3 is a separate constant: a common task over it is a hard error, not a skip.
//   - REQUIRED_TASKS is the audit's seven ids: a missing or renamed id is a hard error.
//   - the recorded action count must EQUAL the declared path's counting steps, so a hidden extra
//     action (or a declared step that silently did nothing) fails even under budget;
//   - success predicates read the product's state, never the step log;
//   - a `fail-now` row that now passes is a stale known failure: a hard error, even report-only;
//   - the step log is canonical on the Node side (`exposeFunction`); the page's mirror is only
//     compared against it, so a page that clears or rewrites its own log is caught.
//
// Environment:
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH  the owned Chromium to launch (an explicit override wins)
//   CONSOLE_GATE_ROOT                   where the artifacts go; default the roomiest tmpfs
//   FLOW_GATE_REPORT_ONLY=1             same as --report-only
//
// Flags:
//   --report-only   product failures do not set a red exit; gate-integrity failures still do
//   --out <file>    where flow-gate.json goes (default: $OUT/flow-gate.json)
//   --only <ids>    development aid: comma-separated task ids to walk (never used in CI)

import { chromium } from 'playwright';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, statfsSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import http from 'node:http';
import { createRequire } from 'node:module';
import { homedir, tmpdir } from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const DIST_INDEX = path.join(WEB, 'dist', 'index.html');

// THE ARTIFACTS BELONG WHERE THE DISK IS NOT THE BOTTLENECK (browser-gate.mjs:41-50 owns the
// reasoning): an explicit CONSOLE_GATE_ROOT stays authoritative, otherwise the roomiest tmpfs.
function gateRoot() {
  const name = `console-flow-gate-${process.pid}-${Date.now()}`;
  if (process.env.CONSOLE_GATE_ROOT) return path.resolve(process.env.CONSOLE_GATE_ROOT);
  try {
    const shm = statfsSync('/dev/shm');
    if (shm.bavail * shm.bsize > 1 << 30) return path.join('/dev/shm', name);
  } catch {}
  return path.join(tmpdir(), name);
}
const OUT = gateRoot();

// THE BROWSER IS FOUND BEFORE IT IS BLAMED (browser-gate.mjs:55-71): explicit override, then
// Playwright's installed answer, then the newest intact cache revision. Never installs anything.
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

// ── flags ────────────────────────────────────────────────────────────────────────────────────
const argv = process.argv.slice(2);
const flag = (name) => argv.includes(name);
const option = (name) => {
  const at = argv.indexOf(name);
  return at >= 0 ? argv[at + 1] : undefined;
};
const REPORT_ONLY = flag('--report-only') || process.env.FLOW_GATE_REPORT_ONLY === '1';
const OUT_JSON = option('--out') ? path.resolve(option('--out')) : path.join(OUT, 'flow-gate.json');
const ONLY = option('--only') ? new Set(option('--only').split(',').map((id) => id.trim())) : null;
const STARTED_AT = Date.now();

// ── the fixture's one clock, one machine, one token ──────────────────────────────────────────
// NOON, because the day counts and the Activity window are reasoned about in local days and noon
// is the hour furthest from both midnight boundaries (browser-gate.mjs:129-144 owns this).
const NOW = (() => {
  const at = new Date();
  at.setHours(12, 0, 0, 0);
  return at.getTime();
})();
const DAY_START = new Date(NOW);
DAY_START.setHours(0, 0, 0, 0);

const DEVICE = {
  // 64 hex, like the live fleet: the Connect sentence carries the id in a URL.
  id: '4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687',
  name: 'DESKTOP-9VH92BJ',
  online: true,
  version: '0.3.42',
  last_seen_ms: NOW,
  last_frame_ms: NOW - 12_000,
  today: { client_calls: 2, failed: 1 },
  host: {
    os: { name: 'Windows', release: 'Windows 11', version: '10.0.26100', arch: 'x86_64' },
    cpu: { cores: 12, percent_used: 6 },
    sessions: [],
    helper: { registered: false, pid: 0, session: 0 },
    restarts: []
  },
  update: {
    current: '0.3.42',
    verdict: { outcome: 'ok', detail: 'started 0.3.42' },
    last_update: null,
    last_check: null
  }
};

const TOOL_NAMES = [
  'terminal.create',
  'terminal.list',
  'terminal.read',
  'terminal.resize',
  'terminal.write',
  'terminal.close',
  'plugins.list',
  'forward.list'
];
const DESTRUCTIVE_TOOLS = new Set(['terminal.create', 'terminal.write']);
const INSTALLER = {
  available: true,
  filename: 'SummriseSetup-0.3.280.exe',
  version: '0.3.280',
  size_bytes: 6_638_339,
  sha256: '26d39c12' + 'ab'.repeat(28)
};

// THE AUDIT WINDOW IS SMALL AND READABLE: one successful call that carries the evidence the
// inspector draws (a command and its output), and one failed call, so the day has a failure and
// the timeline has a bad row. Newest first, as the console serves them.
const AUDIT_OK = {
  ts_ms: NOW - 60_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: null,
  tool: 'runs.exec',
  detail: 'run r-1 exited 0 in 42 ms',
  status: 200,
  caller: 'client',
  evidence: { command: 'echo flow-evidence', output: 'flow-evidence\n' }
};
const AUDIT_FAILED = {
  ts_ms: NOW - 120_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: null,
  tool: 'runs.exec',
  detail: 'jsonrpc error: the command exited 1',
  status: 200,
  caller: 'client'
};
const AUDIT_LINES = [AUDIT_OK, AUDIT_FAILED];

const EXISTING_TOKEN = {
  id: 'flow-token-existing',
  name: 'gate-laptop',
  kind: 'device',
  device_id: DEVICE.id,
  tools: ['terminal.read'],
  allow_destructive: false,
  created_at_ms: NOW - 2 * 60 * 60_000
};

const MARKER = 'flow-marker-7f3a';
const COMMAND = `echo ${MARKER}`;
const TOKEN = 'flow-gate-operator-token';
const ENROLL_CODE = 'flow-enroll-code-0001';

// The one fixture state the gate needs: what the page can change (tokens, terminal writes) and
// what the run asserts on (the stream opened, the marker echoed).
const fixture = {
  signedIn: false,
  tokens: [],
  minted: 0,
  lastMintedToken: null,
  created: 0,
  writes: '',
  writeCalls: 0,
  echoed: false,
  cursor: 0,
  streamOpened: false,
  streamEchoed: false,
  unhandled: [],
  /**
   * The page's hidden work session and transaction (B2b). `created` stays the operator's terminal
   * count; the umbrella's `terminal.create {goal}` has its own id sequence, and every Required
   * no-session call must carry its txn id or the fixture refuses it like a real target.
   */
  work: { seq: 0, sessions: new Map(), txns: new Map() }
};

// Mirrors `device/core/src/registry/txn.rs`: the Required tools the page calls that name no session.
const REQUIRED_NO_SESSION = new Set([
  'browser.close', 'browser.eval', 'browser.navigate', 'browser.open', 'browser.screenshot',
  'browser.shutdown', 'files.list', 'files.mkdir', 'files.read', 'files.write', 'host.restart',
  'memory.list', 'memory.search', 'monitor.add', 'monitor.probe', 'monitor.remove', 'plugins.add',
  'plugins.logs', 'plugins.remove', 'plugins.restart', 'runs.exec', 'screen.capture',
  'system.net_test', 'system.process_kill'
]);
const SESSION_REQUIRED = (name) =>
  `${name}: session_required: this call must ride a session: create one with \`terminal.create\`, then \`txn.begin {session, purpose}\` and pass \`txn\` on calls that name no session`;

/** A task starts from a clean server state: no minted tokens, no writes, no sessions. */
function resetFixture({ tokens = [] } = {}) {
  fixture.tokens = tokens.map((token) => ({ ...token }));
  fixture.minted = 0;
  fixture.lastMintedToken = null;
  fixture.created = 0;
  fixture.writes = '';
  fixture.writeCalls = 0;
  fixture.echoed = false;
  fixture.cursor = 0;
  fixture.streamOpened = false;
  fixture.streamEchoed = false;
  fixture.unhandled = [];
  fixture.work = { seq: 0, sessions: new Map(), txns: new Map() };
}

// ── the slim fixture (browser-gate.mjs:701-1225 is the source of every branch below) ─────────
const json = (body, status = 200) => ({ status, body });
const bodyOf = (request) => {
  try {
    return request.postDataJSON() ?? {};
  } catch {
    return {};
  }
};
const streamRoute = /^\/terminal\/[^/]+\/[^/]+\/stream$/;

function dayCounts(lines) {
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
    const failed =
      Number(line.status) >= 400 ||
      line.ok === false ||
      String(line.detail ?? '').startsWith('jsonrpc error');
    if (line.caller === 'client') {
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

/**
 * Every JSON answer the seven tasks touch. `undefined` is an UNHANDLED request: the caller records
 * it and the run fails, so fixture drift is loud instead of silent (browser-gate's discipline).
 */
function apiReply(request, url) {
  const method = request.method();
  const pathname = url.pathname;

  if (method === 'POST' && pathname === '/auth') {
    if (bodyOf(request).token !== TOKEN) return json({ error: 'invalid_token' }, 401);
    fixture.signedIn = true;
    return json({ token: TOKEN, expires_at_ms: NOW + 60 * 60 * 1000 });
  }
  if (method === 'GET' && pathname === '/session') {
    return json(
      fixture.signedIn
        ? { authenticated: true, email: 'operator@gate.test', via: 'token' }
        : { authenticated: false, access: { configured: false } }
    );
  }
  if (method === 'POST' && pathname === '/logout') {
    fixture.signedIn = false;
    return json({ access_logout: null });
  }
  if (method === 'GET' && pathname === '/health') {
    return json({ status: 'ok', devices: 1, online: 1, version: 'flow-gate' });
  }
  // The device-local bootstrap probe: a console-served page has no such route, so 404 is the
  // honest answer and the console error it logs is excused by URL below.
  if (method === 'GET' && pathname === '/api/panel/bootstrap') {
    return json({ error: 'not_found' }, 404);
  }
  if (method === 'GET' && pathname === '/fleet') return json([DEVICE]);
  if (method === 'GET' && pathname === '/installer') return json(INSTALLER);
  if (method === 'GET' && /^\/fleet\/[^/]+\/connections$/.test(pathname)) return json([]);
  // The console's static registry: the page's one catalogue (D1/O21), descriptions and flags
  // included. `/fleet/:id/tools` is retired; an unexpected request lands in fixture.unhandled.
  if (method === 'GET' && pathname === '/tools') {
    return json(
      TOOL_NAMES.map((name) => ({
        name,
        description: `${name} on the gate machine`,
        destructive: DESTRUCTIVE_TOOLS.has(name)
      }))
    );
  }
  if (method === 'GET' && pathname === '/tokens') return json(fixture.tokens);
  if (method === 'POST' && pathname === '/tokens') {
    const draft = bodyOf(request);
    if (typeof draft.name !== 'string' || !draft.name.trim()) return json({ error: 'invalid_token_draft' }, 400);
    fixture.minted += 1;
    const token = `srm_flow_fixture_${fixture.minted}_never_live`;
    fixture.lastMintedToken = token;
    const metadata = {
      id: `flow-token-minted-${fixture.minted}`,
      name: draft.name.trim(),
      kind: draft.device_ids ? 'fleet' : 'device',
      device_id: draft.device_id ?? '',
      ...(draft.device_ids ? { device_ids: draft.device_ids } : {}),
      tools: Array.isArray(draft.tools) ? draft.tools : [],
      allow_destructive: draft.allow_destructive === true,
      created_at_ms: NOW
    };
    fixture.tokens.push(metadata);
    return json({ ...metadata, token });
  }
  if (method === 'DELETE' && /^\/tokens\/[^/]+$/.test(pathname)) {
    const id = pathname.split('/')[2];
    const at = fixture.tokens.findIndex((token) => token.id === id);
    if (at < 0) return json({ error: 'no_such_token' }, 404);
    fixture.tokens.splice(at, 1);
    return json({ revoked: id });
  }
  if (method === 'POST' && pathname === '/enroll') {
    return json({ code: ENROLL_CODE, expires_at_ms: NOW + 15 * 60_000 });
  }
  if (method === 'GET' && pathname === '/audit') {
    const device = url.searchParams.get('device');
    const scoped = AUDIT_LINES.filter((line) => device === null || line.device_id === device);
    const from = url.searchParams.get('from');
    const to = url.searchParams.get('to');
    if (from !== null || to !== null) {
      const fromMs = Number(from);
      const toMs = Number(to);
      const lines = scoped
        .filter((line) => line.ts_ms >= fromMs && line.ts_ms < toMs)
        .sort((left, right) => right.ts_ms - left.ts_ms);
      return json({ lines, lines_read: scoped.length, at_limit: false });
    }
    return json([...scoped].sort((left, right) => right.ts_ms - left.ts_ms));
  }
  if (method === 'GET' && pathname === '/audit/day') {
    const device = url.searchParams.get('device');
    const source = AUDIT_LINES.filter((line) => device === null || line.device_id === device);
    return json({ ...dayCounts(source), day_start_ms: DAY_START.getTime() });
  }
  if (method === 'GET' && pathname === '/audit/source') {
    return json({
      file: 'audit.jsonl',
      bytes: 8_808_038,
      oldest_ts_ms: DAY_START.getTime() + 1_000,
      newest_ts_ms: NOW,
      max_bytes: 8_388_608,
      rotations: 1,
      rotated: { file: 'audit.1.jsonl', oldest_ts_ms: DAY_START.getTime() - 6 * 60 * 60_000 }
    });
  }
  // The machines are fixtures with no journal; both routes answer the device's own "no journal"
  // shape rather than 404, so the page draws its silence instead of logging an error.
  if (method === 'GET' && pathname === '/journal/read') {
    return json({
      device: url.searchParams.get('device'),
      journal: false,
      oldest_seq: 0,
      last_seq: 0,
      rows: [],
      more: false,
      read_at_ms: NOW,
      unknown: false
    });
  }
  if (method === 'GET' && pathname === '/journal/day') {
    return json({
      device: url.searchParams.get('device'),
      journal: false,
      day_start_ms: Number(url.searchParams.get('from') ?? 0),
      day_end_ms: Number(url.searchParams.get('to') ?? 0),
      oldest_seq: 0,
      last_seq: 0,
      scanned: 0,
      more: false,
      calls: {
        console: { calls: 1, failed: 0 },
        panel: { calls: 0, failed: 0 },
        mesh: { calls: 0, failed: 0 },
        loopback: { calls: 0, failed: 0 },
        unknown: { calls: 0, failed: 0 }
      },
      read_at_ms: NOW,
      unknown: false
    });
  }
  if (method === 'GET' && pathname === '/workspace') {
    return json({ id: 'flow-workspace-0001', name: 'Flow workspace', policy: 'open', principals: 2, granted: [] });
  }
  if (method === 'POST' && pathname === '/mcp') {
    const call = bodyOf(request)?.request?.params;
    const name = call?.name;
    const args = call?.arguments ?? {};
    if (REQUIRED_NO_SESSION.has(name) && !fixture.work.txns.has(String(args.txn ?? ''))) {
      return json({ result: { isError: true, content: [{ type: 'text', text: SESSION_REQUIRED(name) }] } });
    }
    if (name === 'terminal.list') {
      const sessions = [...fixture.work.sessions].map(([id, entry]) => ({
        id,
        kind: 'pty',
        started_at_ms: NOW,
        holder: { kind: 'mesh', token_id: null },
        goal: { text: entry.goal, by: { kind: 'mesh', token_id: null }, at_ms: NOW }
      }));
      if (fixture.created > 0) {
        sessions.push({
          id: `flow-pty-${fixture.created}`,
          kind: 'pty',
          started_at_ms: NOW,
          holder: { kind: 'console', token_id: null },
          goal: null
        });
      }
      return json({ result: { content: [{ type: 'text', text: JSON.stringify(sessions) }] } });
    }
    if (name === 'terminal.screen') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ lines: [MARKER] }) }] } });
    }
    if (name === 'terminal.create') {
      if (typeof args.goal === 'string' && args.goal.length > 0) {
        fixture.work.seq += 1;
        const id = `flow-work-${fixture.work.seq}`;
        fixture.work.sessions.set(id, { txn: null, goal: args.goal });
        return json({ result: { content: [{ type: 'text', text: JSON.stringify({ id }) }] } });
      }
      fixture.created += 1;
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ id: `flow-pty-${fixture.created}` }) }] } });
    }
    // The page's terminal work rides the session's transaction: it begins one after
    // `terminal.create`, and `terminal.close` ends that transaction with the session. The hidden
    // work session's umbrella begins here too.
    if (name === 'txn.begin') {
      const session = String(args.session ?? '');
      const hidden = fixture.work.sessions.get(session);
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
        const txn = `flow-work-txn-${session.slice('flow-work-'.length)}`;
        hidden.txn = txn;
        fixture.work.txns.set(txn, session);
        return json({
          result: { content: [{ type: 'text', text: JSON.stringify({ txn, started_at_ms: NOW, goal_at_start: null }) }] }
        });
      }
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                txn: `flow-txn-${fixture.created}`,
                started_at_ms: NOW,
                goal_at_start: null
              })
            }
          ]
        }
      });
    }
    if (name === 'terminal.resize') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ rows: 24, cols: 80 }) }] } });
    }
    if (name === 'terminal.write') {
      fixture.writes += String(args.data ?? '');
      if (fixture.writes.includes(MARKER)) fixture.echoed = true;
      fixture.writeCalls += 1;
      return json({ result: { content: [{ type: 'text', text: '{}' }] } });
    }
    if (name === 'terminal.read') {
      // THE ECHO: the marker the page typed comes back on the next read; this is not a shell.
      if (fixture.echoed && fixture.cursor === 0) {
        fixture.cursor = MARKER.length + 2;
        return json({ result: { content: [{ type: 'text', text: JSON.stringify({ data: MARKER + '\r\n', cursor: fixture.cursor }) }] } });
      }
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ data: '', cursor: fixture.cursor }) }] } });
    }
    if (name === 'terminal.close') {
      const id = String(args.id ?? '');
      const hidden = fixture.work.sessions.get(id);
      if (hidden) {
        fixture.work.sessions.delete(id);
        if (hidden.txn) fixture.work.txns.delete(hidden.txn);
        return json({ result: { content: [{ type: 'text', text: JSON.stringify({ closed: true, txn_aborted: hidden.txn }) }] } });
      }
      return json({ result: { content: [{ type: 'text', text: '{}' }] } });
    }
    if (name === 'txn.commit' || name === 'txn.abort') {
      const txn = String(args.txn ?? '');
      fixture.work.txns.delete(txn);
      for (const entry of fixture.work.sessions.values()) if (entry.txn === txn) entry.txn = null;
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ txn, state: name === 'txn.commit' ? 'committed' : 'aborted' }) }] } });
    }
    // Memory is a Tools section since the Memory tab retired, so opening Tools reads the
    // machine's memory. The slim fixture answers an empty store: this walk reads the catalogue
    // and the plugin list, not a memory record.
    if (name === 'memory.list' || name === 'memory.search') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ ok: true, results: [] }) }] } });
    }
    if (name === 'plugins.list') {
      return json({ result: { content: [{ type: 'text', text: '[]' }] } });
    }
    // The shell watches services on every destination; this fixture watches none.
    if (name === 'monitor.list') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ ok: true, interval_secs: 15, targets: [] }) }] } });
    }
    if (name === 'forward.list') {
      return json({ result: { content: [{ type: 'text', text: '[]' }] } });
    }
    return undefined;
  }
  return undefined;
}

// ── the page, its icons, and the server ──────────────────────────────────────────────────────
const ICON_FILES = {
  '/favicon.ico': 'icon.png',
  '/assets/icon.png': 'icon.png',
  '/assets/icon-16.png': 'icon-16.png',
  '/assets/icon-32.png': 'icon-32.png'
};

const indexHtml = await readFile(DIST_INDEX).catch((error) => {
  console.error(`flow-gate: cannot read ${DIST_INDEX}: ${error.message}`);
  console.error('flow-gate: build the page first: cd device/console-page/web && npm run build');
  process.exit(2);
});
const ICONS = new Map(await Promise.all(Object.entries(ICON_FILES)
  .map(async ([urlPath, file]) => [urlPath, await readFile(path.resolve(WEB, '../assets', file))])));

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
  // THE ENTRY IDENTITY READ IS A REAL HTTP REQUEST (browser-gate.mjs:1238-1252 owns the P0 story):
  // the console has no /entry/* route, so 404 is its honest answer, and answering it over the wire
  // lets the boot read be measured instead of stubbed.
  if (request.method === 'GET' && url.pathname === '/entry/identity') {
    response.writeHead(404, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
    response.end(JSON.stringify({ error: 'not_found' }));
    return;
  }
  // A STREAM IS ANSWERED BY THE SERVER, NOT BY A ROUTE STUB: a stub is one complete body, and a
  // stream that ends immediately is the failure this must not disguise.
  if (request.method === 'GET' && streamRoute.test(url.pathname)) {
    fixture.streamOpened = true;
    response.writeHead(200, {
      'content-type': 'text/event-stream; charset=utf-8',
      'cache-control': 'no-store',
      'x-accel-buffering': 'no'
    });
    response.write(': stream open\n\n');
    const timer = setInterval(() => {
      if (fixture.echoed && !fixture.streamEchoed) {
        fixture.streamEchoed = true;
        response.write(`event: output\ndata: ${JSON.stringify({ data: MARKER + '\r\n', cursor: MARKER.length + 2 })}\n\n`);
        return;
      }
      response.write(': ping\n\n');
    }, 25);
    request.on('close', () => clearInterval(timer));
    return;
  }
  // THE ACTIVITY STREAM: one empty snapshot and the stream stays open, so EventSource does not
  // reconnect in a loop. Empty because the audit window is already drawn from /audit, and a live
  // duplicate would put a second copy of every row on Activity.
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
  response.writeHead(404, { 'content-type': 'text/plain' });
  response.end('not found');
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const BASE = `http://127.0.0.1:${server.address().port}`;

// ── the recorder (design §3.4) ───────────────────────────────────────────────────────────────
// Installed by `addInitScript`, so it runs before any page script, binds WINDOW CAPTURE (the first
// listener in the event path) and sends each entry to the Node sink. The page keeps a mirror only
// for the tamper check; the Node array is canonical.
function RECORDER() {
  const record = window.__flowRecord; // captured now: reassigning the global cannot redirect it
  const log = [];
  let armed = false;
  let pending = 0;
  let terminalChars = 0;
  let lastCountedAt = -1e9;
  let lastLabel = { el: null, t: -1e9 };

  const label = (el) => String(
    (el.getAttribute && (el.getAttribute('aria-label') || el.getAttribute('title'))) ||
    el.textContent || el.tagName
  ).trim().replace(/\s+/g, ' ').slice(0, 80);
  const emit = (entry) => {
    if (!armed) return;
    const full = { ...entry, seq: log.length + 1, at: location.hash || '#home', t: Math.round(performance.now()) };
    log.push(full);
    pending += 1;
    Promise.resolve(record(full)).finally(() => { pending -= 1; });
  };
  const FOCUSABLE = 'button, a[href], summary, label, select, input, textarea, [role="button"], ' +
    '[role="tab"], [role="menuitem"], [role="option"], [role="switch"], [role="checkbox"], ' +
    '[role="radio"], [tabindex]:not([tabindex="-1"])';

  addEventListener('click', (event) => {
    if (!event.isTrusted) return; // element.click() from app code is not a person
    const target = event.target instanceof Element ? event.target : null;
    if (!target) return;
    const control = target.closest(FOCUSABLE);
    if (!control) return; // plain content: reading, not acting
    const wrapping = control.closest('label');
    if (wrapping && control.matches('input, select, textarea')) {
      if (performance.now() - lastLabel.t < 500 && lastLabel.el === wrapping) return; // label re-dispatch
      lastLabel = { el: wrapping, t: performance.now() };
      lastCountedAt = performance.now();
      return emit({ kind: 'click', name: label(wrapping), tag: 'LABEL' });
    }
    lastCountedAt = performance.now();
    emit({ kind: 'click', name: label(control), tag: control.tagName, role: control.getAttribute('role') });
  }, true);

  addEventListener('keydown', (event) => {
    if (!event.isTrusted) return;
    const el = event.target instanceof Element ? event.target : null;
    const terminal = Boolean(el && el.closest('.xterm'));
    if (event.key === 'Enter') {
      if (terminal) {
        if (terminalChars > 0) {
          terminalChars = 0;
          lastCountedAt = performance.now();
          emit({ kind: 'submit', name: 'terminal line', tag: 'XTERM' });
        }
        return;
      }
      if (el && el.matches('input:not([type="checkbox"]):not([type="radio"]), textarea, select')) {
        lastCountedAt = performance.now();
        emit({ kind: 'submit', name: label(el), tag: el.tagName });
      }
      return; // Enter on a button is its click
    }
    if (terminal) {
      if (event.key === 'Backspace') terminalChars = Math.max(0, terminalChars - 1);
      else if (event.key.length === 1) terminalChars += 1;
      return;
    }
    if (event.key === 'Escape' && document.querySelector('[role="dialog"]')) {
      lastCountedAt = performance.now();
      emit({ kind: 'dismiss', name: 'Escape', tag: el ? el.tagName : 'BODY' });
    }
  }, true);

  addEventListener('paste', (event) => {
    if (!event.isTrusted) return;
    const el = event.target instanceof Element ? event.target : null;
    if (el && el.closest('.xterm')) terminalChars += (event.clipboardData ? event.clipboardData.getData('text') : '').length;
  }, true);

  addEventListener('submit', (event) => {
    if (!event.isTrusted) return;
    if (performance.now() - lastCountedAt < 500) return; // the submit button's click already counted
    lastCountedAt = performance.now();
    emit({ kind: 'submit', name: 'form', tag: 'FORM' });
  }, true);

  addEventListener('change', (event) => {
    if (!event.isTrusted) return;
    const el = event.target instanceof Element ? event.target : null;
    if (!el || !el.matches('select, input[type="checkbox"], input[type="radio"]')) return;
    if (performance.now() - lastCountedAt < 750) return; // the click that chose it is the step
    lastCountedAt = performance.now();
    emit({ kind: 'change', name: label(el), tag: el.tagName });
  }, true);

  // Non-configurable, so page code cannot replace the gate's own controls to fake a quiet run.
  const own = (name, value) => Object.defineProperty(window, name, { value, writable: false, configurable: false });
  own('__flowArm', () => { log.length = 0; armed = true; });
  own('__flowDisarm', () => { armed = false; });
  own('__flowLog', () => log.slice());
  own('__flowFlush', async () => { while (pending > 0) await new Promise((resolve) => setTimeout(resolve, 0)); });
}

// ── steps, tasks, and the table ──────────────────────────────────────────────────────────────
/** @typedef {{do:'click', role?:string, name?:string|RegExp, exact?:boolean, scope?:string, selector?:string}
 *          | {do:'fill', label:string, value:string}
 *          | {do:'type', text:string}
 *          | {do:'press', key:string}
 *          | {do:'expect', role?:string, name?:string, text?:string, selector?:string, hidden?:boolean}} Step */

/** Whether one declared step is a counted human action under rule 13's convention. */
const counts = (step) =>
  step.do === 'click' ? 1
    : step.do === 'press' ? (step.key === 'Enter' ? 1 : 0)
      : step.do === 'change' ? 1
        : 0; // fill, type, expect
const expectedFor = (steps) => steps.reduce((total, step) => total + counts(step), 0);

const heading = (name) => ({ do: 'expect', role: 'heading', name });

const TASKS = [
  {
    id: 'connect-first-machine',
    title: 'First connection to a machine: obtain a usable client configuration',
    common: true,
    budget: 3,
    // Stage4's connect single path rewrote the defect the audit measured: Home's Connect a client
    // opens the Credentials half, and the mint result is ONE ready-to-paste configuration
    // (`Copy client config`) carrying the real token, device-scope included. The audit keeps its
    // original measurement; `fixed` records the redesign that closed the known failure.
    audit: {
      name: '第一次连接一台机器（拿到可用客户端配置）', steps: 6, counted: 5, c2: 'FAIL', evidence: 'flow-audit.md §1',
      fixed: 'Stage4 connect-single-path (2026-12-15): the sheet opens on the credential half and the result offers one config copy carrying the minted token; Home now measures 3 actions.'
    },
    variants: [
      {
        id: 'home',
        expect: 'pass',
        start: { hash: '#home', storage: { 'summrise.selected.device': DEVICE.id }, ready: [heading('Overview')] },
        steps: [
          { do: 'click', role: 'button', name: 'Connect a client' },
          { do: 'fill', label: 'Name', value: 'flow-gate-token' },
          { do: 'click', role: 'button', name: 'Create token' },
          { do: 'click', role: 'button', name: 'Copy client config' }
        ],
        success: async () => {
          const copied = await until('no copied configuration reached the clipboard', async () => {
            const text = await clipboard();
            return text.includes(`${BASE}/mcp/`) ? text : null;
          });
          if (copied.includes('<token>')) throw new Error('the copied configuration still says <token>');
          if (!copied.includes(fixture.lastMintedToken)) throw new Error('the copied configuration carries no minted token');
          if (!copied.includes(`${BASE}/mcp/${DEVICE.id}`)) throw new Error('the copied configuration names the wrong endpoint');
        }
      },
      {
        id: 'access',
        expect: 'pass',
        start: { hash: '#access', ready: [heading('Access')] },
        steps: [
          { do: 'click', role: 'button', name: 'Connect a client' },
          { do: 'fill', label: 'Name', value: 'flow-gate-token' },
          { do: 'click', role: 'button', name: 'Create token' },
          { do: 'click', role: 'button', name: 'Copy client config' }
        ],
        success: async () => {
          const copied = await until('no copied configuration reached the clipboard', async () => {
            const text = await clipboard();
            return text.includes(`${BASE}/mcp/all`) ? text : null;
          });
          if (copied.includes('<token>')) throw new Error('the copied configuration still says <token>');
          if (!copied.includes(fixture.lastMintedToken)) throw new Error('the copied configuration carries no minted token');
        }
      }
    ]
  },
  {
    id: 'home-terminal-command',
    title: 'From Home, open a machine terminal and run one command',
    common: true,
    budget: 3,
    // Stage4's terminal quick-open closed the two defects the audit measured: Home's Open
    // workspace lands on Device → Terminal, and New session opens the default pty directly
    // instead of confirming its own default in a dialog. The walk is Open workspace, New
    // session, Enter: 3 actions. The audit keeps its original measurement; `fixed` records the
    // redesign that closed the known failure.
    audit: {
      name: '首页 → 打开某机器终端 → 执行一条命令', steps: 5, counted: 5, c2: 'FAIL', evidence: 'flow-audit.md §2',
      fixed: 'Stage4 terminal-quick-open (2026-12-15): Open workspace lands on Device → Terminal and New session calls terminal.create directly (no pty confirmation dialog); Home now measures 3 actions.'
    },
    variants: [
      {
        id: 'home',
        expect: 'pass',
        start: { hash: '#home', ready: [heading('Overview')] },
        steps: [
          { do: 'click', role: 'button', name: `Open ${DEVICE.name}` },
          { do: 'click', role: 'button', name: 'New session' },
          // A wait for the shell to be attached, not an action: typing into a terminal that has
          // not rendered yet would lose the command. Focus is still the page's own job — if the
          // terminal did not take it, the marker never reaches the device and success fails.
          { do: 'expect', selector: '.term-host .xterm-rows' },
          { do: 'type', text: COMMAND },
          { do: 'press', key: 'Enter' }
        ],
        success: async (page) => {
          await page.waitForFunction(
            (marker) => document.querySelector('.term-host .xterm-rows')?.textContent?.includes(marker) ?? false,
            MARKER,
            { timeout: 10_000 }
          );
          if (!fixture.writes.includes(MARKER)) throw new Error('the command never reached terminal.write');
          if (!fixture.streamOpened) throw new Error('the page never subscribed to the terminal stream');
        }
      }
    ]
  },
  {
    id: 'open-call-evidence',
    title: 'Open one call and read its evidence',
    common: true,
    budget: 3,
    audit: { name: '查看一次调用的详情（含证据/请求响应）', steps: 1, counted: 1, c2: 'PASS', evidence: 'flow-audit.md §3' },
    variants: [
      {
        id: 'activity',
        expect: 'pass',
        start: { hash: '#activity', ready: [heading('Activity')] },
        steps: [{ do: 'click', selector: '.timeline-row button.timeline-line' }],
        success: async (page) => {
          const aside = page.locator('aside[aria-label="Selected activity evidence"]');
          await aside.waitFor({ state: 'visible', timeout: 10_000 });
          await until('the inspector never named the selected row', async () => {
            const context = (await aside.locator('.activity-inspector-context').textContent()) ?? '';
            return context.includes('runs.exec') ? context : null;
          });
          const body = (await aside.locator('.activity-inspector-body').textContent()) ?? '';
          if (!body.includes('echo flow-evidence')) throw new Error('the inspector body does not carry the row\'s command text');
        }
      }
    ]
  },
  {
    id: 'enroll-machine',
    title: 'Add a machine: read its enrollment command',
    common: true,
    budget: 3,
    audit: { name: '新增一台机器（enroll）', steps: 2, counted: 2, c2: 'PASS', evidence: 'flow-audit.md §4' },
    variants: [
      {
        id: 'home',
        expect: 'pass',
        start: { hash: '#home', ready: [heading('Overview')] },
        steps: [
          { do: 'click', role: 'button', name: 'Add a machine' },
          { do: 'click', role: 'button', name: 'Copy command' }
        ],
        success: async (page) => {
          await page.getByRole('heading', { name: 'Enrollment command', exact: true }).waitFor({ timeout: 10_000 });
          const wanted = `summrise-device.exe --enroll ${BASE} ${ENROLL_CODE} --data C:\\ProgramData\\Summrise`;
          const copied = await until('the enrollment command never reached the clipboard', async () => {
            const text = await clipboard();
            return text.includes('--enroll') ? text : null;
          });
          if (copied !== wanted) throw new Error(`the copied command is ${JSON.stringify(copied)}, not ${JSON.stringify(wanted)}`);
        }
      }
    ]
  },
  {
    id: 'today-failures',
    title: "See today's failed calls",
    common: true,
    budget: 3,
    audit: { name: '查看今日所有失败调用', steps: 1, counted: 1, c2: 'PASS', evidence: 'flow-audit.md §5' },
    variants: [
      {
        id: 'home',
        expect: 'pass',
        start: { hash: '#home', ready: [heading('Overview')] },
        steps: [{ do: 'click', role: 'button', name: /Today \d+ of \d+ calls failed/ }],
        success: async (page) => {
          await page.getByRole('heading', { name: 'Activity', exact: true, level: 1 }).waitFor({ timeout: 10_000 });
          const failures = page.getByRole('button', { name: 'Failures only', exact: true });
          await failures.waitFor({ timeout: 10_000 });
          if (await failures.getAttribute('aria-pressed') !== 'true') {
            throw new Error('the Failures only filter is not pressed after the day\'s failure count was followed');
          }
        }
      }
    ]
  },
  {
    id: 'revoke-client-access',
    title: 'Revoke one client token',
    common: true,
    budget: 3,
    audit: { name: '撤销一个客户端访问', steps: 3, counted: 3, c2: 'PASS（临界）', evidence: 'flow-audit.md §6' },
    variants: [
      {
        id: 'access',
        expect: 'pass',
        start: { hash: '#access', tokens: [EXISTING_TOKEN], ready: [heading('Access')] },
        steps: [
          { do: 'click', role: 'button', name: 'Revoke', exact: true },
          { do: 'click', role: 'button', name: 'Revoke token', scope: '[role="dialog"]' }
        ],
        success: async (page) => {
          // Access owns the token registry directly now (the sheet only mints and hands over):
          // the section's name is the registry's heading, not the old sheet section.
          const region = page.locator('section[aria-label="Clients and tokens"]');
          await region.waitFor({ state: 'visible', timeout: 10_000 });
          await until('the revoked token is still listed', async () => {
            const text = (await region.textContent()) ?? '';
            return text.includes(EXISTING_TOKEN.name) ? null : true;
          });
          if (await page.getByRole('dialog', { name: `Revoke "${EXISTING_TOKEN.name}"?` }).count()) {
            throw new Error('the revoke dialog is still open');
          }
        }
      },
      {
        id: 'home',
        expect: 'pass',
        start: { hash: '#home', storage: { 'summrise.selected.device': DEVICE.id }, tokens: [EXISTING_TOKEN], ready: [heading('Overview')] },
        steps: [
          // Home's Connect a client only mints; the registry (and its Revoke) is Access's, and
          // Home's Tokens action is the one door from the dashboard to it.
          { do: 'click', role: 'button', name: 'Tokens' },
          { do: 'click', role: 'button', name: 'Revoke', exact: true },
          { do: 'click', role: 'button', name: 'Revoke token', scope: '[role="dialog"]' }
        ],
        success: async (page) => {
          const region = page.locator('section[aria-label="Clients and tokens"]');
          await region.waitFor({ state: 'visible', timeout: 10_000 });
          await until('the revoked token is still listed', async () => {
            const text = (await region.textContent()) ?? '';
            return text.includes(EXISTING_TOKEN.name) ? null : true;
          });
          if (await page.getByRole('dialog', { name: `Revoke "${EXISTING_TOKEN.name}"?` }).count()) {
            throw new Error('the revoke dialog is still open');
          }
        }
      }
    ]
  },
  {
    id: 'machine-tools',
    title: "See what a machine has installed: tools and plugins",
    common: true,
    budget: 3,
    audit: { name: '查看某机器装了哪些插件/工具', steps: 1, counted: 1, c2: 'PASS', evidence: 'flow-audit.md §7' },
    variants: [
      {
        id: 'home',
        expect: 'pass',
        start: { hash: '#home', storage: { 'summrise.selected.device': DEVICE.id }, ready: [heading('Overview')] },
        steps: [
          // Home's machine card has one door (Open workspace) since the home-first-screen lane,
          // so the two-action path to the catalogue is the machine's workspace and its Tools
          // tab; the old `N tools · M capabilities` summary button no longer exists on Home.
          { do: 'click', role: 'button', name: `Open ${DEVICE.name}` },
          { do: 'click', role: 'button', name: 'Tools' }
        ],
        success: async (page) => {
          const tab = page.getByRole('button', { name: 'Tools', exact: true });
          if (await tab.getAttribute('aria-current') !== 'page') throw new Error('the Tools tab is not the current machine section');
          await page.getByRole('heading', { name: 'Tools on this machine', exact: true }).waitFor({ timeout: 10_000 });
          await page.getByRole('heading', { name: 'Plugins', exact: true }).waitFor({ timeout: 10_000 });
        }
      }
    ]
  }
];

// THE SEVEN IDS ARE THE AUDIT'S, AND THEY MUST STAY: a deleted or renamed row is a hard error.
const REQUIRED_TASKS = [
  'connect-first-machine',
  'home-terminal-command',
  'open-call-evidence',
  'enroll-machine',
  'today-failures',
  'revoke-client-access',
  'machine-tools'
];
const DEFAULT_BUDGET = 3;
// A COMMON TASK MAY NEVER EXCEED THIS, whatever its row says. Only a non-common task may.
const MAX_BUDGET = 3;

const integrity = [];
const violate = (sentence) => integrity.push(sentence);

/** Meta-checks before anything runs: the table itself is part of what is under test. */
function checkTable() {
  const seen = new Set();
  for (const task of TASKS) {
    if (seen.has(task.id)) violate(`the task id ${task.id} appears twice`);
    seen.add(task.id);
    if (task.common !== true) violate(`${task.id}: the audited tasks are all common`);
    const budget = task.budget ?? DEFAULT_BUDGET;
    if (task.common && budget > MAX_BUDGET) violate(`${task.id}: budget ${budget} exceeds MAX_BUDGET ${MAX_BUDGET}`);
    if (!Array.isArray(task.variants) || task.variants.length === 0) violate(`${task.id}: no start variant`);
    const starts = new Set();
    for (const variant of task.variants) {
      if (starts.has(variant.id)) violate(`${task.id}: the start ${variant.id} appears twice`);
      starts.add(variant.id);
      if (!variant.start || typeof variant.start.hash !== 'string') violate(`${task.id}#${variant.id}: no start hash`);
      if (!Array.isArray(variant.steps) || variant.steps.length === 0) violate(`${task.id}#${variant.id}: no declared steps`);
      if (typeof variant.success !== 'function') violate(`${task.id}#${variant.id}: no success predicate`);
      if (variant.expect === 'fail-now') {
        if (!variant.why) violate(`${task.id}#${variant.id}: a known failure must say why`);
        if (!task.audit) violate(`${task.id}#${variant.id}: a known failure must carry the audit it came from`);
      } else if (variant.expect !== 'pass') {
        violate(`${task.id}#${variant.id}: expect must be 'pass' or 'fail-now'`);
      }
    }
  }
  for (const id of REQUIRED_TASKS) if (!seen.has(id)) violate(`the required task ${id} is missing`);
}
checkTable();
// A malformed table is a setup error (exit 2), not a red gate: nothing was walked, so there is no
// measurement to report - but every sentence is printed, so the table's fault is named.
if (integrity.length > 0) {
  for (const sentence of integrity) console.error(`flow-gate: TABLE: ${sentence}`);
  server.close();
  process.exit(2);
}

// ── the runner ──────────────────────────────────────────────────────────────────────────────
const inputs = {
  fixture: 'HTTP/MCP echo; no real PTY and no native capture',
  html: DIST_INDEX,
  htmlSha256: createHash('sha256').update(indexHtml).digest('hex'),
  gateSha256: createHash('sha256').update(await readFile(fileURLToPath(import.meta.url))).digest('hex'),
  node: process.version,
  playwright: createRequire(import.meta.url).resolve('playwright'),
  playwrightVersion: createRequire(import.meta.url)('playwright/package.json').version,
  executable: EXECUTABLE,
  now: new Date(NOW).toISOString(),
  pid: process.pid
};

if (!existsSync(EXECUTABLE)) {
  console.error(`flow-gate: no installed Chromium at ${EXECUTABLE}; set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH to an existing owned browser`);
  server.close();
  process.exit(2);
}
await mkdir(OUT, { recursive: true });

const recorded = []; // Node-side, canonical
const browser = await chromium.launch({
  executablePath: EXECUTABLE,
  headless: true,
  ignoreDefaultArgs: ['--disable-dev-shm-usage'],
  timeout: 600_000
}).catch((error) => { server.close(); throw error; });
const context = await browser.newContext({
  viewport: { width: 1280, height: 900 },
  permissions: ['clipboard-read', 'clipboard-write']
});
await context.exposeFunction('__flowRecord', (entry) => { recorded.push(entry); });
await context.addInitScript(RECORDER);
const page = await context.newPage();

const pageErrors = [];
page.on('console', (message) => {
  if (message.type() !== 'error') return;
  // The boot-time /entry/identity read and the device-local bootstrap probe are answered 404 by
  // this fixture, which is the loopback console's honest no-such-route answer; the browser logs
  // each as a resource error on every page load. Excused by URL, so no other 404 gets through.
  if (
    message.text().includes('404') &&
    ['/entry/identity', '/api/panel/bootstrap'].some((route) =>
      (message.location()?.url ?? '').includes(route))
  ) return;
  pageErrors.push(message.text());
});
page.on('pageerror', (error) => pageErrors.push('pageerror: ' + error.message));

// The page and its icons come from the loopback server; JSON API answers from apiReply; streams
// reach the server. Anything else on this origin is a fixture gap, recorded and failed.
await page.route('**/*', async (route) => {
  const url = new URL(route.request().url());
  if (url.origin !== BASE) return route.continue();
  if (url.pathname === '/' || url.pathname === '/index.html' || ICONS.has(url.pathname)) return route.continue();
  if (url.pathname === '/events' || url.pathname === '/entry/identity' || streamRoute.test(url.pathname)) return route.continue();
  const reply = apiReply(route.request(), url);
  if (reply === undefined) {
    let callName = '';
    try { callName = route.request().postDataJSON()?.request?.params?.name ?? ''; } catch {}
    fixture.unhandled.push(`${route.request().method()} ${url.pathname}${callName ? ` (${callName})` : ''}`);
    return route.fulfill({ status: 404, headers: { 'cache-control': 'no-store' }, body: JSON.stringify({ error: 'unhandled_fixture_request' }) });
  }
  const headers = { 'cache-control': 'no-store' };
  if (reply.status === 204) return route.fulfill({ status: 204, headers });
  return route.fulfill({
    status: reply.status,
    headers: { ...headers, 'content-type': 'application/json; charset=utf-8' },
    body: JSON.stringify(reply.body)
  });
});

await page.clock.setFixedTime(NOW);

// ONE SIGN-IN FOR EVERY TASK (browser-gate.mjs:2559-2660's shape): the boot read is a real 404,
// the form is drawn from an unauthenticated /session, and the Overview h1 is the signed-in page.
{
  const entryIdentityRead = page.waitForResponse(
    (response) => new URL(response.url()).pathname === '/entry/identity',
    { timeout: 30_000 }
  );
  await page.goto(BASE + '/', { waitUntil: 'domcontentloaded' });
  const answer = await entryIdentityRead;
  if (answer.status() !== 404) throw new Error(`/entry/identity answered ${answer.status()}; the console has no such route`);
  await page.getByRole('heading', { name: 'Sign in to the console' }).waitFor({ timeout: 10_000 });
  await page.getByLabel('Operator token').fill(TOKEN);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: 10_000 });
}

const log = (line) => console.log(`flow-gate: ${line}`);

/** The only place that touches the page for a declared step. */
async function act(step) {
  if (step.do === 'click') {
    const scope = step.scope ? page.locator(step.scope).last() : page;
    const target = step.selector
      ? scope.locator(step.selector)
      : scope.getByRole(step.role, typeof step.name === 'string' ? { name: step.name, exact: step.exact ?? true } : { name: step.name });
    await target.first().click();
  } else if (step.do === 'fill') {
    await page.getByLabel(step.label, { exact: true }).fill(step.value);
  } else if (step.do === 'type') {
    await page.keyboard.type(step.text, { delay: 15 });
  } else if (step.do === 'press') {
    await page.keyboard.press(step.key);
  } else if (step.do === 'expect') {
    const locator = step.selector ? page.locator(step.selector)
      : step.role ? page.getByRole(step.role, step.name === undefined ? {} : { name: step.name, exact: true })
        : page.getByText(step.text, { exact: true });
    await locator.first().waitFor({ state: step.hidden ? 'hidden' : 'visible', timeout: 10_000 });
  } else {
    throw new Error(`unknown step ${JSON.stringify(step)}`);
  }
}

/**
 * Poll a probe until it answers something truthy. The page does its writes in async handlers (a
 * clipboard write, a refetch after a revoke), so reading once right after a click is a race: the
 * predicate reads the PRODUCT's state, and this is how it waits for that state instead of guessing.
 */
async function until(what, probe, { timeout = 10_000, interval = 100 } = {}) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const answer = await probe();
    if (answer) return answer;
    if (Date.now() > deadline) throw new Error(what);
    await new Promise((resolve) => setTimeout(resolve, interval));
  }
}
const clipboard = () => page.evaluate(() => navigator.clipboard.readText());

const settle = async () => {
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await page.evaluate(() => window.__flowFlush());
};
const beginTask = async () => {
  await page.evaluate(() => window.__flowDisarm());
  await settle();
  recorded.length = 0;
  await page.evaluate(() => window.__flowArm());
};
const endTask = async () => {
  await page.evaluate(() => window.__flowDisarm());
  await settle();
  const pageLog = await page.evaluate(() => window.__flowLog());
  if (pageLog.length !== recorded.length) {
    throw new Error(`gate integrity: the page step log has ${pageLog.length} entries, the gate log ${recorded.length}`);
  }
  const at = pageLog.findIndex((entry, index) =>
    entry.seq !== recorded[index].seq || entry.kind !== recorded[index].kind || entry.name !== recorded[index].name);
  if (at >= 0) throw new Error(`gate integrity: entry ${at + 1} differs between the page step log and the gate log`);
  return recorded.slice();
};

/** Navigate to the start, seed storage, reboot at that URL, and wait for the task's ready state. */
async function startTask(variant) {
  await page.goto(BASE + '/' + variant.start.hash, { waitUntil: 'domcontentloaded' });
  const storage = variant.start.storage ?? {};
  await page.evaluate((seed) => {
    localStorage.removeItem('summrise.selected.device');
    for (const [key, value] of Object.entries(seed)) localStorage.setItem(key, value);
  }, storage);
  await page.reload({ waitUntil: 'domcontentloaded' });
  for (const step of variant.start.ready ?? [heading('Overview')]) await act(step);
}

const results = [];
const chosen = TASKS.filter((task) => !ONLY || ONLY.has(task.id));

for (const task of chosen) {
  const budget = task.budget ?? DEFAULT_BUDGET;
  for (const variant of task.variants) {
    const name = `${task.id}#${variant.id}`;
    resetFixture({ tokens: variant.start.tokens ?? [] });
    try {
      await startTask(variant);
      await beginTask();
      let aborted = null;
      try {
        for (const step of variant.steps) {
          await act(step);
          await settle();
        }
      } catch (error) {
        aborted = error;
      }
      const actions = await endTask();
      if (fixture.unhandled.length) {
        throw new Error(`the fixture did not handle: ${fixture.unhandled.join(', ')}`);
      }
      const expected = expectedFor(variant.steps);
      const pathOk = aborted === null && actions.length === expected;
      let successOk = true;
      let successError = null;
      try {
        await variant.success(page);
      } catch (error) {
        successOk = false;
        successError = error.message;
      }
      const budgetOk = actions.length <= budget;
      const pass = pathOk && successOk && budgetOk;
      const knownFail = variant.expect === 'fail-now';
      const failure = aborted?.message
        ?? (!pathOk ? `the walk recorded ${actions.length} action(s), the declared path counts ${expected}`
          : !successOk ? successError
            : !budgetOk ? `${actions.length} actions > budget ${budget}`
              : null);
      results.push({
        id: task.id, variant: variant.id, title: task.title, common: task.common, budget,
        start: variant.start.hash,
        steps: actions.length, expectedActions: expected, pass,
        expect: variant.expect, success: successOk, budgetOk, pathOk,
        actions, failure, knownFail
      });
      // The path is the table's claim about the product: a mismatch means the table no longer
      // describes what it walks, and that is a gate-integrity failure even under budget.
      if (!pathOk && aborted === null) violate(`${name}: ${failure}`);
      if (knownFail) {
        if (pass) violate(`${name}: stale known failure - the task now passes (${actions.length} actions, success true); flip it`);
        if (task.audit && actions.length < task.audit.counted) {
          violate(`${name}: ${actions.length} actions is shorter than the audit's ${task.audit.counted}; update the audit before trusting this path`);
        }
      }
      if (aborted !== null) {
        await page.screenshot({ path: path.join(OUT, `${task.id}-${variant.id}.png`) }).catch(() => {});
      }
      const verdict = pass ? 'PASS' : knownFail ? 'FAIL (known)' : 'FAIL';
      log(`${verdict} ${name} (${actions.length} actions, budget ${budget}, success ${successOk})`);
      if (!pass) {
        actions.forEach((action, index) =>
          log(`  ${index + 1}. ${action.kind} ${JSON.stringify(action.name)} @ ${action.at}`));
        if (failure) log(`  ${failure}`);
        if (aborted !== null) log(`  stopped at step ${actions.length + 1}: ${aborted.message.split('\n')[0]}`);
      }
    } catch (error) {
      // A gate-integrity failure (tampered log, fixture gap, stale known failure...) ends this
      // variant's record with a red line; the table keeps walking so the report is complete.
      const message = error.message.split('\n')[0];
      violate(`${name}: ${message}`);
      results.push({
        id: task.id, variant: variant.id, title: task.title, common: task.common, budget,
        start: variant.start.hash, steps: recorded.length, pass: false,
        expect: variant.expect, success: false, budgetOk: false, pathOk: false,
        actions: recorded.slice(), failure: message, knownFail: variant.expect === 'fail-now'
      });
      await page.screenshot({ path: path.join(OUT, `${task.id}-${variant.id}.png`) }).catch(() => {});
      log(`ERROR ${name}: ${message}`);
    }
  }
}

// A page error that is not excused is a fault of the page, not of the count.
for (const error of pageErrors) violate(`page error: ${error}`);

const productFailures = results.filter((result) => !result.pass && !result.knownFail);
const knownFailures = results.filter((result) => !result.pass && result.knownFail);
const passes = results.filter((result) => result.pass);
const longest = results.reduce((worst, result) => result.steps > worst.steps ? result : worst,
  { steps: -1, id: 'none', variant: '' });
const passed = integrity.length === 0 && productFailures.length === 0;

log(`${chosen.length} tasks, ${results.length} starts: ${passes.length} pass, ${productFailures.length} fail, ${knownFailures.length} known fail, longest ${longest.steps} (${longest.id}#${longest.variant})`);
if (REPORT_ONLY) log(`REPORT-ONLY (${knownFailures.length} known failure${knownFailures.length === 1 ? '' : 's'})`);
if (integrity.length) for (const sentence of integrity) log(`INTEGRITY: ${sentence}`);
log(passed ? 'PASS overall' : 'FAIL overall');

await writeFile(OUT_JSON, JSON.stringify({
  inputs,
  duration_ms: Date.now() - STARTED_AT,
  reportOnly: REPORT_ONLY,
  passed,
  results,
  integrity
}, null, 2) + '\n');
log(`the run's evidence is in ${OUT_JSON}`);

try { await context.close(); } finally {
  try { await browser.close(); } finally {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
}
process.exitCode = integrity.length > 0 ? 1 : passed || REPORT_ONLY ? 0 : 1;
