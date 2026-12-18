#!/usr/bin/env node
// gate-local.mjs — the local-origin browser gate for the local-first page.
//
// `gate:browser` and `gate:device` prove the old hub/console page; this gate proves the page the
// operator actually opens: the one served by this machine's loopback local entry, with no sign-in,
// no operator token and no operator cookie, and a same-origin `/api/local/mcp` door instead of the
// hub `/mcp` + principal envelope. It boots the built `dist/index.html` behind a gate-owned
// loopback fixture (or, with `--device-bin`, a real local-role `summrise-device`) and drives it in
// real Chromium. Nothing here is a mock of the page: the bundle is the committed build.
//
// What the fixture stands in for: the device's own local HTTP surface, exactly as the page-local
// contract states it (2026-12-17):
//   GET  /session            local scope + this machine's name/version/device_id; no Set-Cookie
//   GET  /health             ok, local scope
//   GET  /api/panel          the loopback snapshot (Access card facts; no token value)
//   POST /api/local/mcp      raw JSON-RPC 2.0 (same body an MCP client sends); answers as the owner
//   GET  /events             self-only SSE (snapshot + keep-alive)
//   GET  /api/group/status   404/{joined:false} = not joined; 200 {joined:true,reachable:true,group} =
//                            joined; 200 {joined:true,reachable:false,group} = joined-but-host-
//                            unreachable (cached facts); slow/5xx = failed read
//   POST /api/group/join     {host_peer_id: <64-hex group address>, code}; any other shape is refused
//   /api/group/{fleet,audit,tokens,epoch,enroll,pair,pair/redeem,rename,leave,create,mcp,...} the proxy
//   local panel reads the reused tabs use (/api/panel/ops, /api/panel/files/diff, /journal/read, ...)
// It records every request, refusal and raw MCP body so the assertions are observations, not claims.
//
// The legs and what each one proves:
//   local     first run → onboarding ("This machine is ready" + three choices) → "Use this machine
//             only" → local shell with six Machine tabs (rail + tab strip) → Terminal opens a pty
//             and reads a typed marker back through POST /api/local/mcp (no /mcp, no principal,
//             no token header, no envelope) → avatar "MCP access" card → not-joined group panel →
//             remembered route / first-run Terminal / legacy hashes → no /fleet read, no operator
//             cookie, no login wall, no console.saisi.online request, no "Reading the fleet…".
//   join      onboarding → "Join a group": the address field is labelled as the group address (the
//             host's 64-hex peer id), an IP:port is refused locally with nothing posted, and a
//             valid join posts exactly {host_peer_id, code}; the machine joins as a member and the
//             panel shows the group address from the status answer.
//   unreachable  cached group + hanging `/api/group/status`: the page leaves "checking" for
//             "unreachable" inside the group read bound (5 s) with cached group info shown; local
//             Terminal still opens a pty and reads a marker; the group panel shows the cached facts
//             with an explicit error + Retry, and Retry recovers once the host answers.
//   host-down joined machine whose `/api/group/status` answers 200 {joined:true, reachable:false}:
//             the boot is unreachable with the cached facts the answer carried (no local cache
//             seeded), chip/footer/Fleet nav stay, zero Fleet reads leave the machine, local tabs
//             keep working; Retry re-reads status; when the host returns Retry recovers; a later
//             host-down is picked up by the window-focus refresh with no Retry click.
//   fleet-error  joined machine + hanging `/api/group/fleet`: Fleet Overview shows an explicit
//             error with Retry inside the bound (no "Reading the fleet…" forever), and Retry
//             recovers once the group host answers.
//   joined    mocked group (admin): group chip "Group: home", Fleet nav (Overview/Machines/
//             Activity/Access), rail footer, group panel (id/host/role/members/both MCP endpoints/
//             actions), all four Fleet pages from `/api/group/*` data, machine workspace still
//             works; zero legacy `/fleet`, `/tokens`, `/audit`, `/mcp` reads.
//   member    same group with role member: Fleet gating stays, admin-only group actions are gated,
//             Leave group stays available, and the member can open "Redeem admin pairing code",
//             see a wrong code refused by the host, redeem the admin's code, and then see the
//             cached role/admin actions refresh to admin.
//   group-remote  joined page with the other group machine online: selecting it in the machine
//             selector and opening Files calls `files.list` through `POST /api/group/mcp` (body
//             `{device_id: OTHER_DEVICE_ID, request: <JSON-RPC 2.0>}`, same-origin), never through
//             `/api/local/mcp`; the fixture validates `device_id`; the remote listing renders;
//             selecting this machine back reads Files through `/api/local/mcp` again; strict
//             per-nav-group aria-current holds for the remote machine too.
//   real      only with `--device-bin <path>` / `LOCAL_GATE_DEVICE_BIN`: boots a real local-role
//             `summrise-device` (page embedded, `/api/local/mcp` mounted) and proves the local leg
//             against the real runtime: onboarding, six tabs, real pty marker via `/api/local/mcp`,
//             no login/cookie/fleet/console origin.
//
// Run (from the page package; no package.json edit is needed):
//   cd device/console-page/web && node scripts/gate-local.mjs
//   cd device/console-page/web && node scripts/gate-local.mjs --device-bin /mnt/build/lanes24/target-lf-gate/debug/summrise-device
//   node scripts/gate-local.mjs --only local,fleet-error  # subset while iterating (a gate run is all legs)
//
// Environment:
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH   Chromium to launch (else Playwright's discovery/cache)
//   LOCAL_GATE_ROOT                       artifact directory; default /mnt/build/lanes24/lf-evidence/local-gate
//                                         when its parent exists, else a temp dir. Screenshots + evidence.json go here.
//   LOCAL_GATE_DIST                       optional built page path to test instead of web/dist/index.html
//                                         (for a lane still building its page outside the committed dist)
//   LOCAL_GATE_WAIT_SCALE                 integer >= 1 multiplying wait budgets (default 1; assertions do not move)
//   LOCAL_GATE_DEVICE_BIN                 real `summrise-device` binary for the `real` leg (same as --device-bin)
//   LOCAL_GATE_RELEASE_VERSION            release version the fixture reports (default 2.2.0)
//   LOCAL_GATE_KEEP=1                     keep the real-device throwaway install/data directories
//
// Exit codes: 0 every requested leg passed; 1 a leg failed (screenshots + failure-<leg>.json +
// evidence.json); 2 usage/environment/configuration error (missing build, no Chromium, bad args).

import { chromium } from 'playwright';
import { createHash, randomBytes } from 'node:crypto';
import { spawn } from 'node:child_process';
import {
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync
} from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const SCRIPT = 'gate-local';
const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const REPO = path.resolve(WEB, '../../..');
const DIST_INDEX = process.env.LOCAL_GATE_DIST
  ? path.resolve(process.env.LOCAL_GATE_DIST)
  : path.join(WEB, 'dist', 'index.html');
const ASSETS_DIR = path.resolve(WEB, '..', 'assets');
const EVIDENCE_PARENT = '/mnt/build/lanes24/lf-evidence';
const OUT = path.resolve(
  process.env.LOCAL_GATE_ROOT ||
    (existsSync(EVIDENCE_PARENT) ? path.join(EVIDENCE_PARENT, 'local-gate') : path.join(os.tmpdir(), 'summrise-local-gate'))
);

// Same discovery order as the retired journey harness: an explicit override, then Playwright's
// answer, then the newest intact revision in its cache. It never installs or downloads a browser.
function findChromium() {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  const candidates = [];
  try { candidates.push(chromium.executablePath()); } catch {}
  const cache = path.join(os.homedir(), '.cache', 'ms-playwright');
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
const WAIT_SCALE = (() => {
  const raw = process.env.LOCAL_GATE_WAIT_SCALE;
  if (raw === undefined) return 1;
  const value = Number(raw);
  if (!Number.isFinite(value) || !Number.isInteger(value) || value < 1) {
    console.error(`${SCRIPT}: LOCAL_GATE_WAIT_SCALE must be an integer >= 1 (got ${JSON.stringify(raw)})`);
    process.exit(2);
  }
  return value;
})();
const wait = (ms) => Math.round(ms * WAIT_SCALE);
// A run that has not finished by this deadline is a failed gate, not a reason to hang CI. The
// timer is unref'd: it never keeps an idle process alive, it only fires when some handle leaked.
const GLOBAL_TIMEOUT_MS = (() => {
  const raw = Number(process.env.LOCAL_GATE_GLOBAL_TIMEOUT_MS ?? 360_000);
  return Number.isFinite(raw) && raw > 0 ? raw : 360_000;
})();

const RELEASE_VERSION = process.env.LOCAL_GATE_RELEASE_VERSION || '2.2.0';
const HOSTNAME = 'DESKTOP-9VH92BJ';
const DEVICE_ID = '4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687';
const OTHER_DEVICE_ID = '99dab2e4e4886c5d6fdd106afdc7adea7eae20b4ad4259cc3d15fb5b3e9fdc50';
const OTHER_NAME = 'DESKTOP-84T3LIN';
/** The short machine key the local route carries for the other group machine (first 12 chars). */
const OTHER_MACHINE_KEY = OTHER_DEVICE_ID.slice(0, 12);
const GROUP_ID = 'grp-home-7f3a';
const GROUP_NAME = 'home';
// The group address is the host machine's 64-hex mesh peer id (shown in its Group panel), never an
// IP address or port.
const GROUP_ADDRESS = '9f2c4e7a1b6d8f0a3c5e7b9d1f2a4c6e8b0d2f4a6c8e0b2d4f6a8c0e2b4d6f8a';
const PAIR_CODE = 'pair-9c1d';
const JOIN_CODE = 'home-join-4f2a';
const MEMBER_PAIRING_WRONG = 'wrong-code';
const TOKEN_NAME = 'laptop-ai';
const MARKER = `lf-gate-marker-${randomBytes(4).toString('hex')}`;
const MARKER_UNREACHABLE = `lf-gate-unreachable-${randomBytes(4).toString('hex')}`;

const TAB_ORDER = ['terminal', 'screen', 'files', 'runs', 'tools', 'machine'];
const TAB_LABELS = { terminal: 'Terminal', screen: 'Screen', files: 'Files', runs: 'Runs', tools: 'Tools', machine: 'Machine' };
const FLEET_ORDER = ['overview', 'machines', 'activity', 'access'];
const FLEET_LABELS = { overview: 'Overview', machines: 'Machines', activity: 'Activity', access: 'Access' };

// The page's own `TxnPolicy::Required` no-session tools (mirrored from src/terminalTxn.ts) plus the
// session-bound terminal calls: the fixture refuses a call that skipped its working transaction the
// same way the real device does, so a Files/Runs/Screen/Terminal tab that bypassed the local
// umbrella fails by the device's own rule instead of silently passing on a lenient stub.
const REQUIRED_NO_SESSION = new Set([
  'browser.close', 'browser.eval', 'browser.navigate', 'browser.open', 'browser.screenshot',
  'browser.shutdown', 'files.list', 'files.mkdir', 'files.read', 'files.write', 'host.restart',
  'memory.list', 'memory.search', 'monitor.add', 'monitor.probe', 'monitor.remove', 'plugins.add',
  'plugins.logs', 'plugins.remove', 'plugins.restart', 'runs.exec', 'screen.capture',
  'system.net_test', 'system.process_kill'
]);
const SESSION_TXN_TOOLS = new Set(['terminal.write', 'terminal.read', 'terminal.resize', 'terminal.screen']);

const PNG_1X1 =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';

const TOOL_DEFS = [
  ['terminal.create', 'Open a pty session on this machine.', true],
  ['terminal.write', 'Write bytes into a terminal session.', true],
  ['terminal.read', 'Read terminal output from a cursor.', false],
  ['terminal.resize', 'Resize a terminal session.', false],
  ['terminal.close', 'Close a terminal session.', true],
  ['terminal.list', 'List the live terminal sessions.', false],
  ['terminal.screen', 'Read the last lines of a terminal session.', false],
  ['files.list', 'List one directory inside the workspace files root.', false],
  ['files.read', 'Read one file inside the workspace files root.', false],
  ['files.write', 'Write one file inside the workspace files root.', true],
  ['files.mkdir', 'Create one directory inside the workspace files root.', true],
  ['runs.list', 'List the recorded run history.', false],
  ['runs.get', 'Read one recorded run.', false],
  ['runs.status', 'Check the status of an uncertain run.', false],
  ['runs.exec', 'Execute one command and wait for its result.', true],
  ['screen.capture', 'Capture this machine screen.', false],
  ['host.facts', 'Read this machine host facts.', false],
  ['system.process_list', 'List running processes.', false],
  ['system.process_kill', 'End one process by pid.', true],
  ['system.net_test', 'Resolve a name and connect to one port.', false],
  ['state.get', 'Read this machine state.', false],
  ['journal.get', 'Read journal rows by trace.', false],
  ['journal.read', 'Read a window of this machine journal.', false],
  ['txn.begin', 'Begin a working transaction.', false],
  ['txn.commit', 'Commit a working transaction.', false],
  ['txn.abort', 'Abort a working transaction.', false],
  ['browser.list', 'List browser targets.', false],
  ['browser.open', 'Open a browser target.', true],
  ['browser.navigate', 'Navigate a browser target.', true],
  ['browser.screenshot', 'Capture a browser target.', false],
  ['browser.close', 'Close a browser target.', true],
  ['browser.shutdown', 'Stop the browser.', true],
  ['plugins.list', 'List installed plugins.', false],
  ['plugins.logs', 'Read plugin logs.', true],
  ['plugins.inspect', 'Inspect a plugin directory.', false],
  ['memory.list', 'List remembered entries.', false],
  ['memory.search', 'Search remembered entries.', false],
  ['monitor.list', 'List watched monitors.', false],
  ['monitor.add', 'Add a monitor.', true],
  ['monitor.remove', 'Remove a monitor.', true],
  ['monitor.probe', 'Probe a monitor now.', true],
  ['forward.list', 'List forward rules.', false]
].map(([name, description, destructive]) => ({
  name,
  description,
  inputSchema: { type: 'object', properties: {} },
  annotations: { destructiveHint: destructive, readOnlyHint: !destructive }
}));

// ---------- tiny utilities -------------------------------------------------------------------

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const normalize = (text) => (text ?? '').replace(/\s+/g, ' ').trim();
const sha256Hex = (text) => createHash('sha256').update(text).digest('hex');

function assert(condition, message) {
  if (!condition) throw new Error(message);
}
function assertEqual(actual, expected, label) {
  if (actual !== expected) {
    throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}
function jsonWrite(file, value) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, JSON.stringify(value, null, 2) + '\n');
}
function step(message) {
  console.log(`${SCRIPT}: ${message}`);
}

function parseArgs(argv) {
  const parsed = { only: null, deviceBin: null, keep: false, help: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--help' || arg === '-h') parsed.help = true;
    else if (arg === '--keep') parsed.keep = true;
    else if (arg === '--device-bin') parsed.deviceBin = argv[++index];
    else if (arg.startsWith('--device-bin=')) parsed.deviceBin = arg.slice('--device-bin='.length);
    else if (arg === '--only') parsed.only = String(argv[++index] ?? '').split(',').map((s) => s.trim()).filter(Boolean);
    else if (arg.startsWith('--only=')) parsed.only = arg.slice('--only='.length).split(',').map((s) => s.trim()).filter(Boolean);
    else usageFail(`unknown argument ${JSON.stringify(arg)}`);
  }
  if (!parsed.deviceBin && process.env.LOCAL_GATE_DEVICE_BIN) parsed.deviceBin = process.env.LOCAL_GATE_DEVICE_BIN;
  if (parsed.deviceBin) parsed.deviceBin = path.resolve(parsed.deviceBin);
  return parsed;
}
function usageFail(message) {
  console.error(`${SCRIPT}: ${message}`);
  console.error(`Usage: node scripts/gate-local.mjs [--only local,join,unreachable,host-down,fleet-error,joined,member,group-remote,real] [--device-bin <summrise-device>] [--keep]`);
  process.exit(2);
}
function printHelp() {
  console.log(`gate-local — local-origin real-browser gate for the local-first page

  node scripts/gate-local.mjs [--only local,join,unreachable,host-down,fleet-error,joined,member,group-remote,real] [--device-bin <summrise-device>] [--keep]

Environment: PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH, LOCAL_GATE_ROOT, LOCAL_GATE_WAIT_SCALE,
LOCAL_GATE_DEVICE_BIN, LOCAL_GATE_RELEASE_VERSION, LOCAL_GATE_KEEP.
Exit: 0 pass, 1 a leg failed, 2 usage/environment error.`);
}

// ---------- fixture state and tool answers ---------------------------------------------------

function createState() {
  return {
    startedAt: Date.now(),
    phase: 'fixture',
    base: null,
    port: null,
    requests: [],
    refusals: [],
    setCookies: [],
    fixtureErrors: [],
    unknownRoutes: [],
    held: [],
    sse: new Set(),
    group: {
      mode: 'not_joined',
      role: 'admin',
      otherOnline: false,
      fleetMode: 'healthy',
      auditMode: 'healthy',
      statusCalls: 0,
      statusAt: null,
      fleetCalls: 0,
      fleetAt: null,
      auditCalls: 0,
      auditAt: null,
      tokenCalls: 0,
      epochCalls: 0,
      actionCalls: [],
      joinBodies: [],
      pairRedeemBodies: [],
      mcpBodies: [],
      mcpCalls: [],
      mcpRejected: []
    },
    mcp: {
      posts: [],
      methods: [],
      envelopeViolations: [],
      authHeaderViolations: [],
      calls: [],
      writes: [],
      created: [],
      sessions: new Map(),
      txns: new Map(),
      nextSession: 1,
      nextTxn: 1,
      echoAt: null
    }
  };
}

function groupPayload(state, role = 'admin') {
  // The other group machine is offline by default (the joined/member legs assert the 1 online /
  // 1 offline summary); the group-remote leg sets `otherOnline` so its tabs may call tools.
  const otherOnline = state.group.otherOnline === true;
  return {
    joined: true,
    reachable: true,
    host_peer_id: GROUP_ADDRESS,
    group_name: GROUP_NAME,
    role,
    this_device_id: DEVICE_ID,
    host: GROUP_ADDRESS,
    group: {
      id: GROUP_ID,
      name: GROUP_NAME,
      host: GROUP_ADDRESS,
      role,
      this_device_id: DEVICE_ID,
      members: [
        { id: DEVICE_ID, name: HOSTNAME, online: true, role, last_seen_ms: Date.now() },
        {
          id: OTHER_DEVICE_ID,
          name: OTHER_NAME,
          online: otherOnline,
          role: 'member',
          last_seen_ms: Date.now() - (otherOnline ? 30_000 : 60_000)
        }
      ],
      mcp: { local: `${state.base}/mcp`, group: `${state.base}/mcp/all` }
    },
    mcp: { local: `${state.base}/mcp`, group: `${state.base}/mcp/all` }
  };
}

/**
 * The bounded host-down status the proxy answers for a confirmed membership (`200 {joined:true,
 * reachable:false, …}`): cached facts only, no group id and an empty member list (the host cannot
 * be asked). The page must read this as unreachable, keep the cached facts, and not mark joined.
 */
function unreachableStatusPayload(state, role = 'admin') {
  return {
    joined: true,
    reachable: false,
    cached: true,
    host_peer_id: GROUP_ADDRESS,
    group_name: GROUP_NAME,
    role,
    this_device_id: DEVICE_ID,
    host: GROUP_ADDRESS,
    group: {
      name: GROUP_NAME,
      host: GROUP_ADDRESS,
      role,
      this_device_id: DEVICE_ID,
      members: [],
      mcp: { local: `${state.base}/mcp`, group: `${state.base}/mcp/all` }
    },
    mcp: { local: `${state.base}/mcp`, group: `${state.base}/mcp/all` }
  };
}

/**
 * The cached-group shape the page itself writes to `summrise.local.group`: `writeCachedGroup`
 * stores the parsed `GroupInfo` (camelCase), not the `/api/group/status` envelope. The pre-seeded
 * unreachable leg uses that exact shape so the cache it reads is the cache the page writes.
 */
function cachedGroupInfo(state, role = 'admin') {
  const group = groupPayload(state, role).group;
  return {
    id: group.id,
    name: group.name,
    host: group.host,
    role: group.role,
    thisDeviceId: DEVICE_ID,
    members: group.members.map((member) => ({
      id: member.id,
      name: member.name,
      online: member.online,
      role: member.role,
      lastSeenMs: member.last_seen_ms
    })),
    mcpLocal: group.mcp.local,
    mcpGroup: group.mcp.group
  };
}

function fleetPayload(state) {
  const otherOnline = state.group.otherOnline === true;
  return {
    machines: [
      { id: DEVICE_ID, name: HOSTNAME, online: true, version: RELEASE_VERSION, last_seen_ms: Date.now(), role: 'admin' },
      {
        id: OTHER_DEVICE_ID,
        name: OTHER_NAME,
        online: otherOnline,
        version: RELEASE_VERSION,
        last_seen_ms: Date.now() - (otherOnline ? 30_000 : 60_000),
        role: 'member'
      }
    ]
  };
}

function auditPayload() {
  // One line from yesterday so the Activity Time column has to name the day (a 26-hour-old row
  // read as today when the column showed only `16:30`; see the fixture README's observation 3).
  const previousDay = new Date();
  previousDay.setDate(previousDay.getDate() - 1);
  previousDay.setHours(12, 0, 0, 0);
  return {
    lines: [
      {
        ts_ms: Date.now() - 30_000,
        kind: 'mcp',
        device_id: DEVICE_ID,
        tool: 'terminal.create',
        status: 200,
        sentence: 'Opened a terminal on this machine',
        caller: 'admin',
        token_id: ''
      },
      {
        ts_ms: Date.now() - 120_000,
        kind: 'mcp',
        device_id: OTHER_DEVICE_ID,
        tool: 'files.list',
        status: 200,
        sentence: `Listed files on ${OTHER_NAME}`,
        caller: 'member',
        token_id: 'tok-1'
      },
      {
        ts_ms: previousDay.getTime(),
        kind: 'mcp',
        device_id: OTHER_DEVICE_ID,
        tool: 'files.list',
        status: 200,
        sentence: 'Listed files on the previous day',
        caller: 'member',
        token_id: 'tok-2'
      }
    ]
  };
}

function tokensPayload() {
  return {
    tokens: [
      {
        id: 'tok-1',
        name: TOKEN_NAME,
        kind: 'fleet',
        device_ids: [DEVICE_ID, OTHER_DEVICE_ID],
        allow_destructive: false,
        created_at_ms: Date.now() - 86_400_000,
        last_used_ms: Date.now() - 600_000
      }
    ]
  };
}

function epochPayload() {
  return { epoch: 7, state: 'ready', custody: 'host', updated_at_ms: Date.now() - 3_600_000 };
}

function panelSnapshot(state) {
  return {
    version: RELEASE_VERSION,
    channel: 'canary',
    pid: 42421,
    state: { state: 'running' },
    data_dir: '/tmp/lf-fixture/data',
    mcp_endpoint: `${state.base}/mcp`,
    token_file: '/tmp/lf-fixture/data/token',
    token_command: 'cat /tmp/lf-fixture/data/token',
    events: [],
    updateEvents: [],
    forwardEvents: []
  };
}

function readBody(request) {
  return new Promise((resolve) => {
    const chunks = [];
    let size = 0;
    request.on('data', (chunk) => {
      size += chunk.length;
      if (size <= 4 * 1024 * 1024) chunks.push(chunk);
    });
    request.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    request.on('error', () => resolve(''));
    request.on('aborted', () => resolve(''));
  });
}

function pickHeaders(headers) {
  const get = (name) => {
    const value = headers[name];
    return value === undefined ? null : Array.isArray(value) ? value.join(', ') : String(value);
  };
  return {
    origin: get('origin'),
    referer: get('referer'),
    secFetchSite: get('sec-fetch-site'),
    secFetchMode: get('sec-fetch-mode'),
    contentType: get('content-type'),
    accept: get('accept'),
    cookiePresent: Boolean(headers.cookie),
    authorizationPresent: Boolean(headers.authorization),
    principalCredentialPresent: Boolean(headers['x-summrise-principal-credential']),
    userAgent: (get('user-agent') ?? '').slice(0, 120)
  };
}

function mcpSession(state, id) {
  let session = state.mcp.sessions.get(id);
  if (!session) {
    session = { id, input: '', output: '', kind: 'pty', goal: null, createdAt: Date.now() };
    state.mcp.sessions.set(id, session);
  }
  return session;
}

/** Everything the page has written to one terminal session, in order (the page may batch or split). */
function writtenBySession(state, sessionId) {
  return state.mcp.writes
    .filter((write) => write.id === sessionId)
    .map((write) => write.data)
    .join('');
}

function workingSessionTxn(state, sessionId) {
  for (const [txnId, txn] of state.mcp.txns) {
    if (txn.state === 'working' && txn.session === sessionId) return txnId;
  }
  return null;
}

function workingDeviceTxn(state) {
  for (const [txnId, txn] of state.mcp.txns) {
    if (txn.state === 'working' && txn.session === null) return txnId;
  }
  return null;
}

function workingTxn(state, txnId) {
  const txn = state.mcp.txns.get(String(txnId ?? ''));
  return txn && txn.state === 'working' ? txn : null;
}

function sessionRequired(name) {
  return {
    isError: true,
    text: `session_required: ${name}: this call must ride a working transaction (begin one with \`txn.begin\`, then pass \`txn\` or name the session)`
  };
}

/**
 * One `tools/call` answer for the fixture. Returns `{contentText}`, `{data}`, `{isError, text}`, or
 * `null` for an unknown tool. The fixture mirrors the device's transaction rules: a Required
 * no-session tool needs a working device-scope transaction, and a session-bound terminal call
 * needs the session's own working transaction.
 */
function mcpTool(state, name, args) {
  const mcp = state.mcp;
  const id = String(args.id ?? '');
  if (SESSION_TXN_TOOLS.has(name)) {
    const session = mcp.sessions.get(id);
    if (!session) return { isError: true, text: `unknown_session: ${name}: no session ${JSON.stringify(id)} on this machine` };
    const txn = workingSessionTxn(state, id) ?? workingTxn(state, args.txn);
    if (!txn) return sessionRequired(name);
    if (name === 'terminal.write') {
      const data = String(args.data ?? '');
      session.input += data;
      // A real pty echoes what it receives; the page reads that echo back through `terminal.read`.
      session.output += data;
      mcp.writes.push({ id, data, at: Date.now() });
      if (session.input.includes(MARKER) && mcp.echoAt === null) mcp.echoAt = Date.now();
      return { data: {} };
    }
    if (name === 'terminal.read') {
      const cursor = Number.isFinite(Number(args.cursor)) ? Math.max(0, Math.floor(Number(args.cursor))) : 0;
      const data = session.output.slice(cursor);
      return { data: { data, cursor: session.output.length, alive: true } };
    }
    if (name === 'terminal.resize') {
      return { data: { rows: Number(args.rows) || 24, cols: Number(args.cols) || 80 } };
    }
    // terminal.screen
    const lines = session.output.split(/\r?\n/).filter(Boolean);
    const take = Math.max(1, Number(args.lines) || 8);
    return { data: { lines: lines.slice(-take) } };
  }
  if (REQUIRED_NO_SESSION.has(name)) {
    if (!workingTxn(state, args.txn)) return sessionRequired(name);
  }
  switch (name) {
    case 'terminal.create': {
      const sessionId = `lf-pty-${mcp.nextSession++}`;
      const goal = typeof args.goal === 'string' && args.goal !== '' ? args.goal : null;
      const session = {
        id: sessionId,
        input: '',
        output: '',
        kind: String(args.kind ?? 'pty'),
        goal,
        createdAt: Date.now()
      };
      mcp.sessions.set(sessionId, session);
      mcp.created.push({ id: sessionId, args: { ...args }, goal, at: Date.now() });
      return { data: { id: sessionId, kind: session.kind, started_at_ms: session.createdAt } };
    }
    case 'terminal.close': {
      mcp.sessions.delete(id);
      for (const [txnId, txn] of [...mcp.txns]) {
        if (txn.session === id) mcp.txns.delete(txnId);
      }
      return { data: { closed: true } };
    }
    case 'terminal.list': {
      const rows = [...mcp.sessions.values()].map((session) => ({
        id: session.id,
        kind: session.kind,
        started_at_ms: session.createdAt,
        holder: { kind: 'local', token_id: null },
        goal: session.goal ? { text: session.goal, by: { kind: 'local', token_id: null }, at_ms: session.createdAt } : null
      }));
      return { data: rows };
    }
    case 'txn.begin': {
      const txnId = `txn-local-${mcp.nextTxn++}`;
      const session = typeof args.session === 'string' && args.session !== '' ? args.session : null;
      const purpose = typeof args.purpose === 'string' ? args.purpose : null;
      mcp.txns.set(txnId, { session, purpose, state: 'working', startedAt: Date.now() });
      return { data: { txn: txnId, session, purpose, state: 'working', started_at_ms: Date.now() } };
    }
    case 'txn.abort':
    case 'txn.commit': {
      const txnId = String(args.txn ?? '');
      const txn = mcp.txns.get(txnId);
      if (!txn) return { isError: true, text: `txn_unknown: ${name}: no working transaction ${JSON.stringify(txnId)}` };
      txn.state = name === 'txn.commit' ? 'committed' : 'aborted';
      mcp.txns.delete(txnId);
      return { data: { txn: txnId, state: txn.state, reason: args.reason ?? null } };
    }
    case 'files.list':
      return { data: [{ name: 'notes.txt', kind: 'file', len: 18 }, { name: 'workspace', kind: 'directory', len: 0 }] };
    case 'files.read':
      return { contentText: `fixture file for ${String(args.path ?? '')}\n` };
    case 'files.write':
    case 'files.mkdir':
      return { data: { path: String(args.path ?? ''), bytes: String(args.content ?? '').length } };
    case 'runs.list':
      return {
        data: [
          {
            id: 'run-lf-1',
            command: 'echo lf-gate-run',
            args: [],
            cwd: '/tmp/lf-fixture',
            exit_code: 0,
            timed_out: false,
            duration_ms: 12,
            started_at_ms: Date.now() - 4_000,
            stdout_bytes: 13,
            stderr_bytes: 0
          }
        ]
      };
    case 'runs.get':
      return {
        data: {
          id: String(args.id ?? 'run-lf-1'),
          command: 'echo lf-gate-run',
          args: [],
          cwd: '/tmp/lf-fixture',
          exit_code: 0,
          timed_out: false,
          duration_ms: 12,
          started_at_ms: Date.now() - 4_000,
          stdout_bytes: 13,
          stderr_bytes: 0
        }
      };
    case 'runs.status':
      return {
        data: {
          id: String(args.id ?? 'run-lf-1'),
          state: 'succeeded',
          exit_code: 0,
          output: 'lf-gate-run\n',
          cursor: 12,
          next_cursor: null,
          truncated: false,
          pruned: false,
          history_recorded: true
        }
      };
    case 'runs.exec':
      return { data: { id: 'run-lf-2', command: String(args.command ?? 'echo'), exit_code: 0, timed_out: false, duration_ms: 5, stdout_bytes: 0, stderr_bytes: 0 } };
    case 'screen.capture':
      return { data: { data: PNG_1X1, width: 1, height: 1, cursor: 0 } };
    case 'browser.list':
      return { data: [] };
    case 'host.facts':
      return {
        data: {
          ok: true,
          machine: { hostname: HOSTNAME, os: 'linux', arch: 'x86_64' },
          os: { name: 'linux', version: '6.8' },
          cpu: { cores: 8, model: 'fixture' },
          memory: { total_bytes: 16 * 1024 * 1024 * 1024, available_bytes: 8 * 1024 * 1024 * 1024 },
          uptime_s: 1234,
          disks: [],
          sessions: [],
          helper: { active: true }
        }
      };
    case 'system.process_list':
      return {
        data: [
          { pid: 1, name: 'init', memory_kb: 1024 },
          { pid: 4242, name: 'summrise-device', memory_kb: 82_000 }
        ]
      };
    case 'state.get':
      return { data: { health: { status: 'ok', version: RELEASE_VERSION, uptime_s: 1234, poisoned: false }, state: {}, events: [] } };
    case 'journal.read':
      return { data: { rows: [], last_seq: 0, oldest_seq: null } };
    case 'journal.get':
      return { data: { rows: [] } };
    case 'plugins.list':
      return { data: [] };
    case 'plugins.inspect':
      return { data: { ok: false, error: 'no plugin at that path' } };
    case 'plugins.logs':
      return { data: { lines: [] } };
    case 'memory.list':
    case 'memory.search':
      return { data: { ok: true, results: [] } };
    case 'monitor.list':
      return { data: { ok: true, interval_secs: 15, targets: [] } };
    case 'forward.list':
      return { data: [] };
    default:
      return null;
  }
}

function holdResponse(state, entry, response) {
  entry.status = 'held';
  state.held.push({ entry, response });
  response.on('close', () => {
    state.held = state.held.filter((item) => item.response !== response);
  });
}

async function handleRequest(request, response, html, state) {
  const url = new URL(request.url ?? '/', 'http://127.0.0.1');
  const pathname = url.pathname;
  const method = (request.method ?? 'GET').toUpperCase();
  const bodyText = await readBody(request);
  const entry = {
    at: Date.now(),
    method,
    path: pathname,
    search: url.search,
    headers: pickHeaders(request.headers),
    body: bodyText.length > 8000 ? `${bodyText.slice(0, 8000)}…` : bodyText,
    bodyLength: bodyText.length,
    status: null
  };
  state.requests.push(entry);

  const reply = (status, payload, headers = {}) => {
    if (response.writableEnded || response.destroyed) return;
    entry.status = status;
    if (status >= 400) state.refusals.push({ method, path: pathname, search: url.search, status, body: typeof payload === 'string' ? payload.slice(0, 200) : JSON.stringify(payload).slice(0, 200) });
    const contentType = headers['content-type'] ?? 'application/json; charset=utf-8';
    const body = typeof payload === 'string' || Buffer.isBuffer(payload) ? payload : JSON.stringify(payload);
    response.writeHead(status, { 'cache-control': 'no-store', 'content-type': contentType, ...headers });
    response.end(body);
  };
  const json = (status, payload, headers) => reply(status, payload, headers);
  const notFound = () => json(404, { error: 'not_found' });

  // --- the built page and its icons ---------------------------------------------------------
  if (method === 'GET' && (pathname === '/' || pathname === '/app' || pathname === '/index.html')) {
    return reply(200, html, { 'content-type': 'text/html; charset=utf-8' });
  }
  if (method === 'GET' && pathname.startsWith('/assets/')) {
    const name = path.basename(pathname);
    const file = path.join(ASSETS_DIR, name);
    if (existsSync(file) && statSync(file).isFile()) {
      return reply(200, readFileSync(file), { 'content-type': name.endsWith('.png') ? 'image/png' : 'application/octet-stream' });
    }
    return reply(404, { error: 'not_found' });
  }
  if (method === 'GET' && pathname === '/favicon.ico') {
    response.writeHead(204);
    return response.end();
  }

  // --- probes / session -----------------------------------------------------------------------
  if (method === 'GET' && pathname === '/session') {
    return json(200, {
      authenticated: true,
      email: null,
      via: 'local',
      scope: 'local',
      device_id: DEVICE_ID,
      name: HOSTNAME,
      version: RELEASE_VERSION
    });
  }
  if (method === 'GET' && pathname === '/health') {
    return json(200, { status: 'ok', version: RELEASE_VERSION, role: 'local', scope: 'local', uptime_s: 1234, devices: 0 });
  }
  if (method === 'GET' && pathname === '/entry/identity') {
    return notFound();
  }
  if (method === 'GET' && pathname === '/api/panel/bootstrap') {
    return notFound();
  }
  if (method === 'GET' && pathname === '/installer') {
    return notFound();
  }

  // --- the local page MCP door ----------------------------------------------------------------
  if (method === 'POST' && pathname === '/api/local/mcp') {
    return handleLocalMcp(entry, bodyText, response, state, reply);
  }

  // --- events SSE -----------------------------------------------------------------------------
  if (method === 'GET' && pathname === '/events') {
    entry.status = 200;
    response.writeHead(200, {
      'content-type': 'text/event-stream; charset=utf-8',
      'cache-control': 'no-store',
      'x-accel-buffering': 'no'
    });
    response.write(': stream open\n\n');
    response.write(`event: snapshot\ndata: ${JSON.stringify({ lines: [], running: [] })}\n\n`);
    state.sse.add(response);
    const timer = setInterval(() => {
      if (!response.writableEnded) response.write(': ping\n\n');
    }, 15_000);
    const cleanup = () => {
      clearInterval(timer);
      state.sse.delete(response);
    };
    // `request`'s 'close' and `response`'s 'close' are not the same event; the keep-alive timer
    // must be cleared on whichever fires when the browser context goes away, or Node never exits.
    request.on('close', cleanup);
    response.on('close', cleanup);
    return undefined;
  }

  // --- local panel reads the reused tabs use --------------------------------------------------
  if (method === 'GET' && pathname === '/api/panel') return json(200, panelSnapshot(state));
  if (method === 'GET' && pathname === '/api/panel/ops') {
    return json(200, { schema_version: 1, session: null, machine_work: false, missing_session: false, operations: [], truncated: false });
  }
  if (method === 'GET' && pathname === '/api/panel/txns') {
    return json(200, { txns: [], working: [], ended: [] });
  }
  if (method === 'GET' && pathname === '/api/panel/files/diff') {
    return json(404, { error: 'no_baseline', message: 'there is no baseline for this session in this boot' });
  }
  if (method === 'POST' && pathname === '/api/panel/update') {
    return json(200, { ok: true, queued: true });
  }
  if (method === 'POST' && /^\/api\/panel\/session\/[^/]+\/end$/.test(pathname)) {
    return json(200, { ok: true });
  }
  if (method === 'POST' && /^\/api\/panel\/txns\/[^/]+\/abort$/.test(pathname)) {
    return json(200, { ok: true });
  }
  if (method === 'GET' && pathname === '/journal/read') {
    return json(200, { journal: true, rows: [], last_seq: 0, oldest_seq: null });
  }

  // --- the group proxy (all under /api/group/*) -----------------------------------------------
  if (pathname === '/api/group' || pathname.startsWith('/api/group/')) {
    return handleGroup(entry, method, pathname, url.searchParams, bodyText, response, state, reply);
  }

  state.unknownRoutes.push(`${method} ${pathname}`);
  return notFound();
}

function handleLocalMcp(entry, bodyText, response, state, reply) {
  let body = null;
  let parseError = false;
  try {
    body = JSON.parse(bodyText);
  } catch {
    parseError = true;
  }
  const post = {
    at: Date.now(),
    raw: bodyText.length > 4000 ? `${bodyText.slice(0, 4000)}…` : bodyText,
    headers: entry.headers,
    body,
    parseError
  };
  state.mcp.posts.push(post);
  const hasEnvelope =
    body !== null && typeof body === 'object' && !Array.isArray(body) &&
    ('device_id' in body || 'grant' in body || 'request' in body);
  if (hasEnvelope) state.mcp.envelopeViolations.push({ raw: post.raw, at: post.at });
  if (entry.headers.authorizationPresent || entry.headers.principalCredentialPresent) {
    state.mcp.authHeaderViolations.push({ raw: post.raw, headers: entry.headers, at: post.at });
  }
  if (parseError) {
    return reply(400, { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } });
  }
  if (body === null || typeof body !== 'object' || Array.isArray(body) || body.jsonrpc !== '2.0' || typeof body.method !== 'string') {
    return reply(400, { jsonrpc: '2.0', id: body?.id ?? null, error: { code: -32600, message: 'Invalid Request' } });
  }
  const id = body.id ?? null;
  const method = body.method;
  state.mcp.methods.push({ method, at: Date.now() });
  const params = body.params && typeof body.params === 'object' ? body.params : {};
  const result = (value) => reply(200, { jsonrpc: '2.0', id, result: value });
  const rpcError = (code, message) => reply(200, { jsonrpc: '2.0', id, error: { code, message } });

  if (method === 'initialize') {
    return result({
      protocolVersion: '2025-06-18',
      capabilities: { tools: {} },
      serverInfo: { name: 'summrise-device', version: RELEASE_VERSION }
    });
  }
  if (method === 'ping') return result({});
  if (method === 'tools/list') return result({ tools: TOOL_DEFS });
  if (method === 'tools/call') {
    const name = typeof params.name === 'string' ? params.name : '';
    const args = params.arguments && typeof params.arguments === 'object' && !Array.isArray(params.arguments) ? params.arguments : {};
    state.mcp.calls.push({ name, args: { ...args }, at: Date.now() });
    const outcome = mcpTool(state, name, args);
    if (outcome === null) {
      state.unknownRoutes.push(`MCP ${name}`);
      return rpcError(-32601, `unknown tool ${name}`);
    }
    if (outcome.isError) {
      return result({ isError: true, content: [{ type: 'text', text: outcome.text }] });
    }
    if (typeof outcome.contentText === 'string') {
      return result({ content: [{ type: 'text', text: outcome.contentText }] });
    }
    return result({ content: [{ type: 'text', text: JSON.stringify(outcome.data) }] });
  }
  return rpcError(-32601, `Method not found: ${method}`);
}

function handleGroup(entry, method, pathname, searchParams, bodyText, response, state, reply) {
  const group = state.group;
  const json = (status, payload) => reply(status, payload);
  const parseBody = () => {
    try {
      return JSON.parse(bodyText || '{}');
    } catch {
      return null;
    }
  };
  if (method === 'GET' && pathname === '/api/group/status') {
    group.statusCalls += 1;
    if (group.statusAt === null) group.statusAt = Date.now();
    if (group.mode === 'not_joined') return json(404, { error: 'not_found' });
    if (group.mode === 'hang') return holdResponse(state, entry, response);
    if (group.mode === 'error') return json(500, { error: 'group_unavailable', message: 'the group host did not answer' });
    if (group.mode === 'host_down') return json(200, unreachableStatusPayload(state, group.role));
    return json(200, groupPayload(state, group.role));
  }
  if (method === 'GET' && pathname === '/api/group/fleet') {
    group.fleetCalls += 1;
    if (group.fleetAt === null) group.fleetAt = Date.now();
    if (group.fleetMode === 'hang') return holdResponse(state, entry, response);
    if (group.fleetMode === 'error') return json(503, { error: 'group_unavailable', message: 'the group host did not answer' });
    return json(200, fleetPayload(state));
  }
  if (method === 'GET' && pathname === '/api/group/audit') {
    group.auditCalls += 1;
    if (group.auditAt === null) group.auditAt = Date.now();
    if (group.auditMode === 'hang') return holdResponse(state, entry, response);
    if (group.auditMode === 'error') return json(503, { error: 'group_unavailable', message: 'the group host did not answer' });
    return json(200, auditPayload());
  }
  if (method === 'GET' && pathname === '/api/group/tokens') {
    group.tokenCalls += 1;
    return json(200, tokensPayload());
  }
  if (method === 'POST' && pathname === '/api/group/tokens') {
    group.actionCalls.push('tokens.create');
    const body = parseBody() ?? {};
    return json(201, {
      id: 'tok-2',
      name: String(body.name ?? 'new token'),
      kind: 'fleet',
      device_ids: [DEVICE_ID, OTHER_DEVICE_ID],
      allow_destructive: Boolean(body.allow_destructive),
      created_at_ms: Date.now(),
      token: 'lf-fixture-token-shown-once'
    });
  }
  if (method === 'DELETE' && /^\/api\/group\/tokens\/[^/]+$/.test(pathname)) {
    group.actionCalls.push('tokens.revoke');
    return json(200, { ok: true });
  }
  if (method === 'GET' && pathname === '/api/group/epoch') {
    group.epochCalls += 1;
    return json(200, epochPayload());
  }
  if (method === 'POST' && pathname === '/api/group/enroll') {
    group.actionCalls.push('enroll');
    return json(200, { host: GROUP_ADDRESS, code: JOIN_CODE, expires_at_ms: Date.now() + 600_000 });
  }
  if (method === 'POST' && pathname === '/api/group/pair') {
    group.actionCalls.push('pair');
    if (group.role !== 'admin') {
      return json(403, {
        error: { code: 'admin_required', message: 'only a group admin can issue a pairing code' },
        message: 'only a group admin can issue a pairing code'
      });
    }
    return json(200, { code: PAIR_CODE, host: GROUP_ADDRESS, expires_at_ms: Date.now() + 600_000 });
  }
  if (method === 'POST' && pathname === '/api/group/pair/redeem') {
    group.actionCalls.push('pair.redeem');
    const body = parseBody() ?? {};
    group.pairRedeemBodies.push(body);
    // The host checks the one-time code; a wrong code is a 400 with its own sentence, and a valid
    // redemption makes this machine admin so the status refresh that follows reports the new role.
    if (body.code !== PAIR_CODE) {
      return json(400, {
        error: { code: 'invalid_code', message: 'the pairing code is invalid or has expired' },
        message: 'the pairing code is invalid or has expired'
      });
    }
    group.role = 'admin';
    return json(200, { ok: true, role: 'admin' });
  }
  if (method === 'POST' && pathname === '/api/group/rename') {
    group.actionCalls.push('rename');
    return json(200, groupPayload(state, group.role));
  }
  if (method === 'POST' && pathname === '/api/group/leave') {
    group.actionCalls.push('leave');
    group.mode = 'not_joined';
    return json(200, { joined: false });
  }
  if (method === 'POST' && pathname === '/api/group/create') {
    group.actionCalls.push('create');
    group.mode = 'joined';
    group.role = 'admin';
    return json(200, groupPayload(state, 'admin'));
  }
  if (method === 'POST' && pathname === '/api/group/join') {
    group.actionCalls.push('join');
    const body = parseBody() ?? {};
    group.joinBodies.push(body);
    const host = typeof body.host_peer_id === 'string' ? body.host_peer_id.trim() : '';
    const code = typeof body.code === 'string' ? body.code.trim() : '';
    // The contract is `{host_peer_id, code}` with the host's 64-hex peer id; the old `host` alias
    // and a private IP:port are refused, so a page that regresses fails here as the real proxy would.
    const keys = Object.keys(body).sort().join(',');
    if (keys !== 'code,host_peer_id' || !/^[0-9a-f]{64}$/i.test(host) || code === '') {
      return json(400, {
        error: {
          code: 'invalid_host',
          message: "the group address must be the host's 64-character mesh peer id (the Group address shown on the host's admin panel)"
        },
        message: "the group address must be the host's 64-character mesh peer id (the Group address shown on the host's admin panel)"
      });
    }
    group.mode = 'joined';
    group.role = 'member';
    return json(200, groupPayload(state, 'member'));
  }
  if (method === 'POST' && pathname === '/api/group/mcp') {
    const body = parseBody();
    const request = body !== null && typeof body === 'object' && !Array.isArray(body) ? body.request : null;
    const deviceId = body !== null && typeof body === 'object' && !Array.isArray(body) ? body.device_id : null;
    // The page's group proxy contract: `{device_id: <a group machine>, request: <JSON-RPC 2.0>}`.
    // Validate both fields here, as the real proxy does before it dials the host; a malformed body
    // is a 400 and is recorded as rejected so the leg can prove the fixture refused it.
    const knownDevice = deviceId === DEVICE_ID || deviceId === OTHER_DEVICE_ID;
    if (
      !knownDevice ||
      request === null ||
      typeof request !== 'object' ||
      Array.isArray(request) ||
      request.jsonrpc !== '2.0' ||
      typeof request.method !== 'string'
    ) {
      group.mcpRejected.push({ body, reason: 'device_id must name a group machine and request must be a JSON-RPC 2.0 request' });
      return json(400, {
        error: {
          code: 'device_required',
          message: 'device_id must name a group machine and request must be a JSON-RPC 2.0 request'
        },
        message: 'device_id must name a group machine and request must be a JSON-RPC 2.0 request'
      });
    }
    group.actionCalls.push('mcp');
    group.mcpBodies.push(body);
    const params = request.params !== null && typeof request.params === 'object' ? request.params : {};
    const name = typeof params.name === 'string' ? params.name : '';
    const args = params.arguments !== null && typeof params.arguments === 'object' && !Array.isArray(params.arguments) ? params.arguments : {};
    group.mcpCalls.push({
      deviceId,
      method: request.method,
      name,
      args: { ...args },
      id: request.id ?? null,
      poll: body.poll === true,
      at: Date.now()
    });
    if (request.method !== 'tools/call') {
      return json(200, {
        jsonrpc: '2.0',
        id: request.id ?? 1,
        error: { code: -32601, message: `the group proxy fixture only serves tools/call, got ${request.method}` }
      });
    }
    const outcome = mcpTool(state, name, args);
    if (outcome === null) {
      return json(200, { jsonrpc: '2.0', id: request.id ?? 1, error: { code: -32601, message: `unknown tool ${name}` } });
    }
    if (outcome.isError) {
      return json(200, { jsonrpc: '2.0', id: request.id ?? 1, result: { isError: true, content: [{ type: 'text', text: outcome.text }] } });
    }
    return json(200, {
      jsonrpc: '2.0',
      id: request.id ?? 1,
      result: { content: [{ type: 'text', text: typeof outcome.contentText === 'string' ? outcome.contentText : JSON.stringify(outcome.data) }] }
    });
  }
  if (method === 'POST' && /^\/api\/group\/machines\/[^/]+\/remove$/.test(pathname)) {
    group.actionCalls.push('machines.remove');
    return json(200, { ok: true });
  }
  return json(404, { error: 'not_found' });
}

async function startFixture(html, state) {
  const server = http.createServer((request, response) => {
    handleRequest(request, response, html, state).catch((error) => {
      state.fixtureErrors.push(String(error?.message ?? error));
      try {
        if (!response.headersSent) {
          response.writeHead(500, { 'content-type': 'application/json' });
          response.end(JSON.stringify({ error: 'fixture_error', message: String(error?.message ?? error) }));
        } else {
          response.end();
        }
      } catch {
        /* socket already gone */
      }
    });
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const port = server.address().port;
  state.port = port;
  state.base = `http://127.0.0.1:${port}`;
  return {
    base: state.base,
    port,
    close: async () => {
      for (const item of state.held) {
        try {
          item.response.destroy();
        } catch {
          /* already gone */
        }
      }
      state.held = [];
      for (const sse of [...state.sse]) {
        try {
          sse.end();
        } catch {
          /* already gone */
        }
      }
      state.sse.clear();
      server.closeAllConnections?.();
      await new Promise((resolve) => server.close(resolve));
    }
  };
}

// ---------- page listeners and assertions ----------------------------------------------------

function createListeners() {
  return { requests: [], responses: [], requestFailures: [], consoleErrors: [], pageErrors: [], setCookies: [] };
}

function attachListeners(page, listeners) {
  page.on('request', (request) => {
    let url;
    try {
      url = new URL(request.url());
    } catch {
      return;
    }
    listeners.requests.push({
      url: request.url(),
      origin: url.origin,
      path: url.pathname,
      search: url.search,
      method: request.method(),
      resourceType: request.resourceType(),
      postData: request.postData() ?? null
    });
  });
  page.on('response', (response) => {
    let url;
    try {
      url = new URL(response.url());
    } catch {
      return;
    }
    const setCookie = response.headers()['set-cookie'] ?? null;
    if (setCookie) listeners.setCookies.push({ path: url.pathname, setCookie: setCookie.slice(0, 60) });
    listeners.responses.push({
      url: response.url(),
      origin: url.origin,
      path: url.pathname,
      method: response.request().method(),
      status: response.status(),
      setCookie
    });
  });
  page.on('requestfailed', (request) => {
    let url;
    try {
      url = new URL(request.url());
    } catch {
      return;
    }
    listeners.requestFailures.push({
      url: request.url(),
      origin: url.origin,
      path: url.pathname,
      method: request.method(),
      failure: request.failure()?.errorText ?? 'failed'
    });
  });
  page.on('console', (message) => {
    if (message.type() !== 'error') return;
    listeners.consoleErrors.push({ text: message.text(), url: message.location()?.url ?? '' });
  });
  page.on('pageerror', (error) => listeners.pageErrors.push(String(error?.message ?? error)));
}

async function installProbes(context, storage) {
  await context.addInitScript(
    ({ keys }) => {
      window.__lfGate = { readingFleet: [], readingGroup: [], storageSet: [] };
      try {
        for (const [key, value] of Object.entries(keys ?? {})) {
          if (localStorage.getItem(key) === null) localStorage.setItem(key, value);
        }
        window.__lfGate.storageSet = Object.keys(keys ?? {});
      } catch {
        /* storage for about:blank or a blocked store; the page itself tolerates both */
      }
      const record = () => {
        try {
          const text = document.body ? document.body.innerText : '';
          if (/Reading the fleet/i.test(text)) window.__lfGate.readingFleet.push(Date.now());
          if (/Reading the group/i.test(text)) window.__lfGate.readingGroup.push(Date.now());
        } catch {
          /* document not ready yet */
        }
      };
      const start = () => {
        record();
        new MutationObserver(record).observe(document.documentElement, {
          childList: true,
          subtree: true,
          characterData: true
        });
        setInterval(record, 40);
      };
      if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
      else start();
    },
    { keys: storage ?? {} }
  );
}

async function waitForCondition(check, { timeoutMs = 10_000, interval = 100, label = 'condition' } = {}) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      const value = await check();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await sleep(interval);
  }
  throw new Error(
    `timed out after ${timeoutMs} ms waiting for ${label}${lastError ? ` (last error: ${lastError.message})` : ''}`
  );
}

async function shellState(page) {
  return page.evaluate(() => {
    const shell = document.querySelector('[data-lf-shell]');
    if (!shell) return null;
    return {
      onboarding: String(shell.getAttribute('data-onboarding') ?? ''),
      groupState: String(shell.getAttribute('data-group-state') ?? '')
    };
  });
}

async function waitForShell(page, expected, timeoutMs = 25_000) {
  try {
    await waitForCondition(
      async () => {
        const current = await shellState(page);
        if (!current) return false;
        if (expected.onboarding !== undefined && current.onboarding !== expected.onboarding) return false;
        if (expected.groupState !== undefined && current.groupState !== expected.groupState) return false;
        return current;
      },
      { timeoutMs: wait(timeoutMs), interval: 120, label: `shell ${JSON.stringify(expected)}` }
    );
  } catch (error) {
    const current = await shellState(page).catch(() => null);
    const text = await page.locator('body').innerText().catch(() => '');
    throw new Error(`${error.message}; saw ${JSON.stringify(current)}; body=${JSON.stringify(normalize(text).slice(0, 400))}`);
  }
}

async function waitForHash(page, want, timeoutMs = 15_000) {
  try {
    await page.waitForFunction((target) => location.hash === target, want, { timeout: wait(timeoutMs) });
  } catch (error) {
    const actual = await page.evaluate(() => location.hash).catch(() => '?');
    throw new Error(`expected hash ${want}, got ${actual} (${error.message})`);
  }
}

async function bodyText(page) {
  return normalize(await page.locator('body').innerText().catch(() => ''));
}

async function assertNoBusy(page, label) {
  await waitForCondition(async () => (await page.locator('[aria-busy="true"]:visible').count()) === 0, {
    timeoutMs: wait(15_000),
    interval: 150,
    label: `${label}: no visible loading skeleton`
  });
}

async function assertNoReadingFleet(page) {
  const probe = await page.evaluate(() => window.__lfGate ?? null);
  assert(probe !== null, 'the page never ran the gate probe (addInitScript)');
  assert(probe.readingFleet.length === 0, `the page rendered "Reading the fleet" (${probe.readingFleet.length} sample(s))`);
  const text = await bodyText(page);
  assert(!/Reading the fleet/i.test(text), `the page text carries "Reading the fleet": ${JSON.stringify(text.slice(0, 240))}`);
}

async function assertNoLoginWall(page, label = 'page') {
  const info = await page.evaluate(() => {
    const visible = (el) => el.getClientRects().length > 0;
    const text = (document.body?.innerText ?? '').replace(/\s+/g, ' ').trim();
    const passwordInputs = document.querySelectorAll('input[type="password"]').length;
    const tokenInputs = [...document.querySelectorAll('input')]
      .filter((input) => {
        const name = `${input.getAttribute('name') ?? ''} ${input.getAttribute('id') ?? ''} ${input.getAttribute('aria-label') ?? ''} ${input.getAttribute('placeholder') ?? ''}`;
        return /operator|password|secret/i.test(name) || /operator token/i.test(name);
      })
      .map((input) => input.getAttribute('name') ?? input.getAttribute('aria-label') ?? 'input');
    const signInControls = [...document.querySelectorAll('button, a, [role="button"], [role="tab"]')]
      .filter((el) => visible(el) && /^(sign in|log in|login|sign in to the console)$/i.test((el.textContent ?? '').trim()))
      .map((el) => (el.textContent ?? '').trim());
    // The onboarding/local-only copy says "no operator token" and "no sign-in": a login wall is
    // the positive prompt, not the negation. The controls above are the primary check; this text
    // check only catches the old sign-in heading/instruction.
    const signInText = /sign in to the console|enter your operator token|operator-token sign-in|sign in with (the |your )?operator/i.test(text);
    const authLinks = [...document.querySelectorAll('a[href]')]
      .map((el) => el.getAttribute('href') ?? '')
      .filter((href) => /^\/?(auth|next|login|logout)\b/.test(href));
    return { passwordInputs, tokenInputs, signInControls, signInText, authLinks };
  });
  assert(info.passwordInputs === 0, `${label}: a password input is present`);
  assert(info.tokenInputs.length === 0, `${label}: an operator-token input is present: ${info.tokenInputs.join(', ')}`);
  assert(info.signInControls.length === 0, `${label}: a sign-in control is present: ${info.signInControls.join(', ')}`);
  assert(!info.signInText, `${label}: the login wall copy is on screen`);
  assert(info.authLinks.length === 0, `${label}: a link to the retired auth route is present: ${info.authLinks.join(', ')}`);
}

async function assertNoOperatorCookie(page, context, listeners, state, label = 'page') {
  const cookies = await context.cookies();
  assert(cookies.length === 0, `${label}: the browser holds cookie(s): ${cookies.map((cookie) => `${cookie.name}@${cookie.domain}`).join(', ')}`);
  const documentCookie = await page.evaluate(() => document.cookie);
  assertEqual(documentCookie, '', `${label}: document.cookie`);
  assertEqual(listeners.setCookies.length, 0, `${label}: Set-Cookie response header count`);
  assertEqual(state.setCookies.length, 0, `${label}: fixture Set-Cookie count`);
}

async function assertNoExternalRequests(page, listeners, state, base, label = 'page') {
  const baseOrigin = new URL(base).origin;
  const external = listeners.requests.filter((request) => {
    try {
      const url = new URL(request.url);
      return (url.protocol === 'http:' || url.protocol === 'https:') && url.origin !== baseOrigin;
    } catch {
      return false;
    }
  });
  assert(
    external.length === 0,
    `${label}: the page requested non-local origin(s): ${[...new Set(external.map((request) => request.url))].join(', ')}`
  );
  const consoleOrigin = listeners.requests.filter((request) => /console\.saisi\.online/i.test(request.url));
  assert(consoleOrigin.length === 0, `${label}: the page requested console.saisi.online`);
  const domRefs = await page.evaluate(() => {
    const hits = [];
    try {
      if (document.documentElement.outerHTML.includes('console.saisi.online')) hits.push('rendered DOM');
      for (const el of document.querySelectorAll('[href],[src],[action]')) {
        const value = el.getAttribute('href') ?? el.getAttribute('src') ?? el.getAttribute('action') ?? '';
        if (value.includes('console.saisi.online')) hits.push(`attribute ${value}`);
      }
      for (let index = 0; index < localStorage.length; index += 1) {
        const key = localStorage.key(index) ?? '';
        const value = localStorage.getItem(key) ?? '';
        if (`${key} ${value}`.includes('console.saisi.online')) hits.push(`localStorage ${key}`);
      }
    } catch {
      /* the DOM probe is best-effort; network requests are the primary assertion */
    }
    return hits;
  });
  assert(domRefs.length === 0, `${label}: the rendered page references console.saisi.online: ${domRefs.join('; ')}`);
  assert(state.unknownRoutes.length === 0, `${label}: unexpected route(s) reached the fixture: ${[...new Set(state.unknownRoutes)].join(', ')}`);
}

function normalizeRefusal(entry) {
  return { path: entry.path, status: entry.status };
}

/**
 * Page hygiene: only the expected boot refusals (and, on the unreachable leg, the two deliberately
 * hanging group reads) may fail; no uncaught page error, no other console error, no route the
 * fixture does not know, and no Set-Cookie.
 */
function assertPageClean({ listeners, state, label, allowedRefusals = [], allowedFailedPaths = [], resourceErrorSlack = 0 }) {
  const unexpected = listeners.responses
    .filter((response) => response.status >= 400)
    .filter(
      (response) =>
        !allowedRefusals.some(
          (allowed) => allowed.path === response.path && (allowed.status === undefined || allowed.status === response.status)
        )
    );
  assert(
    unexpected.length === 0,
    `${label}: unexpected HTTP refusal(s): ${unexpected.map((response) => `${response.status} ${response.path}`).join('; ')}`
  );
  assert(listeners.pageErrors.length === 0, `${label}: uncaught page error(s): ${listeners.pageErrors.join(' || ')}`);
  // A request the browser cancels during a document change is `net::ERR_ABORTED`; the boot probes,
  // the status read, the `/events` SSE and static assets (the icon the browser re-fetches on a
  // reload) may be cancelled that way (the gate reloads the page for the remembered/legacy
  // routes). An aborted data read is still a failure.
  const effectiveFailures = listeners.requestFailures.filter(
    (failure) =>
      !(
        failure.failure === 'net::ERR_ABORTED' &&
        (ABORT_TOLERANT_PATHS.has(failure.path) || ABORT_TOLERANT_ASSET.test(failure.path))
      )
  );
  const badFailures = effectiveFailures.filter((failure) => !allowedFailedPaths.includes(failure.path));
  assert(
    badFailures.length === 0,
    `${label}: failed request(s): ${badFailures.map((failure) => `${failure.method} ${failure.path} (${failure.failure})`).join('; ')}`
  );
  const resourceErrors = listeners.consoleErrors.filter((line) => /Failed to load resource|net::ERR_/i.test(line.text));
  const otherErrors = listeners.consoleErrors.filter((line) => !/Failed to load resource|net::ERR_/i.test(line.text));
  assert(otherErrors.length === 0, `${label}: unexpected console error(s): ${otherErrors.map((line) => line.text).join(' || ')}`);
  const allowedFailures = effectiveFailures.filter((failure) => allowedFailedPaths.includes(failure.path)).length;
  const allowedResourceErrors = listeners.responses.filter((response) => response.status >= 400).length + allowedFailures + resourceErrorSlack;
  assert(
    resourceErrors.length <= allowedResourceErrors,
    `${label}: console reported ${resourceErrors.length} failed resource(s) for ${allowedResourceErrors} expected failure(s): ${resourceErrors.map((line) => line.text).join(' || ')}`
  );
  assert(
    state.fixtureErrors.length === 0,
    `${label}: the fixture itself failed: ${state.fixtureErrors.join(' || ')}`
  );
}

function assertForbiddenRequests(requests, rules, label) {
  const hits = [];
  for (const request of requests) {
    for (const rule of rules) {
      if (rule.pattern.test(request.path)) {
        hits.push(`${request.method} ${request.path}${request.search ?? ''} (${rule.name})`);
        break;
      }
    }
  }
  assert(hits.length === 0, `${label}: forbidden request(s): ${[...new Set(hits)].join('; ')}`);
}

const HUB_LEGACY_FORBIDDEN = [
  // The retired hub boot probes. The local-first boot resolves /session first and skips both; the
  // local origin has neither route, so any request for them is a legacy boot running by mistake.
  { name: '/entry/identity', pattern: /^\/entry\/identity(\/|$)/ },
  { name: '/api/panel/bootstrap', pattern: /^\/api\/panel\/bootstrap(\/|$)/ },
  { name: '/fleet', pattern: /^\/fleet(\/|$)/ },
  { name: '/tokens', pattern: /^\/tokens(\/|$)/ },
  { name: '/grants', pattern: /^\/grants(\/|$)/ },
  { name: '/workspace', pattern: /^\/workspace(\/|$)/ },
  { name: '/enroll', pattern: /^\/enroll(\/|$)/ },
  { name: '/members', pattern: /^\/members(\/|$)/ },
  { name: '/devices', pattern: /^\/devices(\/|$)/ },
  { name: '/principal', pattern: /^\/principal(\/|$)/ },
  { name: '/mcp (hub)', pattern: /^\/mcp(\/|$)/ },
  { name: '/audit', pattern: /^\/audit(\/|$)/ },
  { name: '/journal/day', pattern: /^\/journal\/day$/ },
  { name: '/terminal stream', pattern: /^\/terminal\// },
  { name: '/tools', pattern: /^\/tools$/ },
  { name: '/api/state', pattern: /^\/api\/state$/ },
  { name: '/api/authorize', pattern: /^\/api\/authorize$/ },
  { name: '/auth', pattern: /^\/auth$/ },
  { name: '/next', pattern: /^\/next(\/|$)/ },
  { name: '/logout', pattern: /^\/logout$/ }
];

const LOCAL_ONLY_FORBIDDEN = [
  ...HUB_LEGACY_FORBIDDEN,
  { name: '/api/group non-status', pattern: /^\/api\/group\/(?!status$)/ }
];

const EXPECTED_BOOT_REFUSALS = [
  // The fixture serves no installer; `/installer` (the Machine tab's update card read) is the one
  // 404 the local page tolerates. The retired `/entry/identity` and `/api/panel/bootstrap` probes
  // are deliberately absent: the local-first boot must not ask for them, so a 404 on either fails.
  { path: '/installer', status: 404 }
];

const EXPECTED_LOCAL_REFUSALS = [...EXPECTED_BOOT_REFUSALS, { path: '/api/group/status', status: 404 }];

// Probe/stream paths the browser legitimately cancels when the gate changes the document (remembered
// route, legacy hashes). `net::ERR_ABORTED` on anything else stays a failure.
const ABORT_TOLERANT_PATHS = new Set(['/events', '/api/group/status']);
// Static leaves are re-requested on every reload and may be cancelled by the next navigation; they
// carry no data read. The icon is the one the browser asks for alongside the document.
const ABORT_TOLERANT_ASSET = /^(\/assets\/|\/favicon)/;

// ---------- DOM readers ----------------------------------------------------------------------

async function readTabs(page) {
  return page.evaluate(() => {
    const visible = (el) => el.getClientRects().length > 0;
    const read = (root, attr) =>
      [...root.querySelectorAll(`[${attr}]`)]
        .filter(visible)
        .map((el) => ({
          key: el.getAttribute(attr),
          label: (el.textContent ?? '').replace(/\s+/g, ' ').trim(),
          current: el.getAttribute('aria-current') === 'page',
          ariaCurrent: el.getAttribute('aria-current'),
          disabled: el.disabled === true || el.getAttribute('aria-disabled') === 'true'
        }));
    const rail = document.querySelector('aside.lf-rail');
    const machineNav = rail?.querySelector('nav[aria-label="Machine"]');
    const fleetNav = rail?.querySelector('nav[aria-label="Fleet"]');
    const strip = document.querySelector('nav.lf-tabs');
    return {
      railTabs: machineNav ? read(machineNav, 'data-lf-tab') : [],
      fleet: fleetNav ? read(fleetNav, 'data-lf-fleet') : [],
      stripTabs: strip ? read(strip, 'data-lf-workspace-tab') : [],
      railFleetPresent: Boolean(fleetNav),
      stripPresent: Boolean(strip)
    };
  });
}

/** The group chip's visible text, without the caret the joined/unreachable chips draw. */
async function chipText(page) {
  const raw = await page.locator('[data-lf-group-chip]').first().innerText();
  return normalize(raw).replace(/\s*▾\s*$/, '').trim();
}

async function assertNoFleetNav(page, label) {
  const tabs = await readTabs(page);
  assert(!tabs.railFleetPresent, `${label}: the Fleet nav is mounted while not joined`);
  assertEqual(tabs.fleet.length, 0, `${label}: [data-lf-fleet] buttons while not joined`);
  assertEqual(await page.locator('aside.lf-rail [data-lf-fleet]').count(), 0, `${label}: [data-lf-fleet] in the rail`);
}

/**
 * The first Tab stop is a `Skip to content` link; activating it focuses main and leaves the
 * address alone (the local route table owns the hash: `#main` is not a route and must not replace
 * the route the operator was on).
 */
async function assertSkipLink(page, label) {
  const before = await page.evaluate(() => {
    const focusables = [
      ...document.querySelectorAll('a[href],button,input,select,textarea,summary,[tabindex]:not([tabindex="-1"])')
    ].filter((el) => {
      const rect = el.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0 && getComputedStyle(el).visibility !== 'hidden';
    });
    const first = focusables[0];
    return {
      hash: location.hash,
      firstClass: typeof first?.className === 'string' ? first.className : null,
      firstText: (first?.textContent ?? '').replace(/\s+/g, ' ').trim(),
      skip: document.querySelector('a.skip-link')?.textContent?.trim() ?? null,
      main: document.querySelector('main#main') !== null
    };
  });
  assertEqual(before.skip, 'Skip to content', `${label}: skip link text`);
  assert(before.main, `${label}: skip link target main#main is missing`);
  assertEqual(before.firstClass, 'skip-link', `${label}: first focusable is not the skip link (${JSON.stringify(before)})`);
  assert(before.firstText === 'Skip to content', `${label}: first focusable is not the skip link text: ${JSON.stringify(before.firstText)}`);
  await page.locator('a.skip-link').focus();
  await page.keyboard.press('Enter');
  const after = await page.evaluate(() => ({
    hash: location.hash,
    mainFocused: document.activeElement === document.querySelector('main#main'),
    activeTag: document.activeElement?.tagName ?? null
  }));
  assert(after.mainFocused, `${label}: skip link did not move focus to main (active=${after.activeTag})`);
  assertEqual(after.hash, before.hash, `${label}: skip link changed the address`);
}

/**
 * At 760 px the rail hides every label. Each rail button must still carry an accessible name and
 * a tooltip (`aria-label`/`title`), and the hidden text must not be what names it.
 */
async function assertNarrowRailNames(page, label) {
  const before = page.viewportSize();
  await page.setViewportSize({ width: 760, height: 800 });
  await page.waitForTimeout(150);
  const rail = await page.evaluate(() =>
    [...document.querySelectorAll('aside.lf-rail button')]
      .filter((el) => el.getClientRects().length > 0)
      .map((el) => ({
        key: el.getAttribute('data-lf-tab') ?? el.getAttribute('data-lf-fleet') ?? 'brand',
        text: (el.innerText || '').trim(),
        ariaLabel: el.getAttribute('aria-label'),
        title: el.getAttribute('title')
      }))
  );
  await page.setViewportSize(before);
  const navButtons = rail.filter((entry) => entry.key !== 'brand');
  assert(navButtons.length >= 6, `${label}: narrow rail lost its navigation buttons (${rail.length})`);
  assert(navButtons.every((entry) => entry.text === ''), `${label}: narrow rail still shows its hidden labels: ${JSON.stringify(navButtons.filter((entry) => entry.text !== ''))}`);
  for (const entry of rail) {
    assert(entry.ariaLabel && entry.ariaLabel.trim() !== '', `${label}: narrow rail button "${entry.key}" has no aria-label`);
    assert(entry.title && entry.title.trim() !== '', `${label}: narrow rail button "${entry.key}" has no title`);
  }
  const machine = navButtons.filter((entry) => TAB_ORDER.includes(entry.key));
  assertEqual(machine.map((entry) => entry.ariaLabel).join(','), TAB_ORDER.map((tab) => TAB_LABELS[tab]).join(','), `${label}: narrow rail Machine labels`);
  const fleet = navButtons.filter((entry) => FLEET_ORDER.includes(entry.key));
  if (fleet.length > 0) {
    assertEqual(fleet.map((entry) => entry.ariaLabel).join(','), FLEET_ORDER.map((p) => FLEET_LABELS[p]).join(','), `${label}: narrow rail Fleet labels`);
  }
  assertEqual(rail.filter((entry) => entry.key === 'brand').map((entry) => entry.ariaLabel).join(','), 'Summrise', `${label}: narrow rail brand label`);
}

async function assertTabActive(page, tab, { title = 'This machine', machine = 'this' } = {}) {
  await waitForHash(page, `#machine/${machine}/${tab}`);
  await page.locator(`[data-lf-tab-body][data-lf-tab="${tab}"]`).waitFor({ state: 'visible', timeout: wait(15_000) });
  const stateInfo = await page.evaluate((tabKey) => {
    const visible = (el) => el.getClientRects().length > 0;
    const rail = document.querySelector('aside.lf-rail');
    const machineNav = rail?.querySelector('nav[aria-label="Machine"]');
    const strip = document.querySelector('nav.lf-tabs');
    const current = (root) =>
      root ? [...root.querySelectorAll('[data-lf-tab]')].filter((el) => visible(el) && el.getAttribute('aria-current') === 'page').map((el) => el.getAttribute('data-lf-tab')) : [];
    // The rail marks the destination with `aria-current="page"`; the in-page tab strip marks its
    // own selection with `aria-current="page"` too. Exactly one tab is current in each navigation
    // group (rail Machine nav: one; workspace tab strip: one) — no `data-active` fallback.
    const currentStrip = (root) =>
      root
        ? [...root.querySelectorAll('[data-lf-workspace-tab]')]
            .filter((el) => visible(el) && el.getAttribute('aria-current') === 'page')
            .map((el) => el.getAttribute('data-lf-workspace-tab'))
        : [];
    const railCurrent = current(machineNav);
    const stripCurrent = currentStrip(strip);
    const titleEl = document.querySelector('h1[data-lf-page-title], [data-lf-page-title]');
    const breadcrumb = document.querySelector('[data-lf-breadcrumb]');
    return {
      railCurrent,
      stripCurrent,
      titleTag: titleEl ? titleEl.tagName : null,
      title: titleEl ? (titleEl.textContent ?? '').replace(/\s+/g, ' ').trim() : null,
      breadcrumb: breadcrumb ? (breadcrumb.textContent ?? '').replace(/\s+/g, ' ').trim() : null,
      panelCurrent: [...document.querySelectorAll('[data-lf-fleet][aria-current="page"]')].length
    };
  }, tab);
  assertEqual(stateInfo.railCurrent.join(','), tab, `rail Machine tab aria-current for ${tab}`);
  assertEqual(stateInfo.stripCurrent.join(','), tab, `tab strip active tab for ${tab}`);
  assertEqual(stateInfo.panelCurrent, 0, `Fleet button current while on machine tab ${tab}`);
  assertEqual(stateInfo.titleTag, 'H1', `one h1[data-lf-page-title] for ${tab}`);
  assertEqual(stateInfo.title, title, `page title for ${tab}`);
  assert(stateInfo.breadcrumb !== null, `breadcrumb missing for ${tab}`);
  return stateInfo;
}

async function assertFleetActive(page, pageKey, { title = FLEET_LABELS[pageKey] } = {}) {
  await waitForHash(page, `#fleet/${pageKey}`);
  const stateInfo = await page.evaluate((key) => {
    const visible = (el) => el.getClientRects().length > 0;
    const rail = document.querySelector('aside.lf-rail');
    const fleetNav = rail?.querySelector('nav[aria-label="Fleet"]');
    const machineNav = rail?.querySelector('nav[aria-label="Machine"]');
    const strip = document.querySelector('nav.lf-tabs');
    const current = (root) =>
      root ? [...root.querySelectorAll('[data-lf-fleet]')].filter((el) => visible(el) && el.getAttribute('aria-current') === 'page').map((el) => el.getAttribute('data-lf-fleet')) : [];
    const currentMachine = (root) =>
      root ? [...root.querySelectorAll('[data-lf-tab]')].filter((el) => visible(el) && el.getAttribute('aria-current') === 'page').map((el) => el.getAttribute('data-lf-tab')) : [];
    const titleEl = document.querySelector('h1[data-lf-page-title], [data-lf-page-title]');
    const breadcrumb = document.querySelector('[data-lf-breadcrumb]');
    return {
      fleetCurrent: current(fleetNav),
      machineCurrent: currentMachine(machineNav),
      stripCurrent: currentMachine(strip),
      stripPresent: strip !== null,
      titleTag: titleEl ? titleEl.tagName : null,
      title: titleEl ? (titleEl.textContent ?? '').replace(/\s+/g, ' ').trim() : null,
      breadcrumb: breadcrumb ? (breadcrumb.textContent ?? '').replace(/\s+/g, ' ').trim() : null
    };
  }, pageKey);
  assertEqual(stateInfo.fleetCurrent.join(','), pageKey, `Fleet nav aria-current for ${pageKey}`);
  assertEqual(stateInfo.machineCurrent.length, 0, `a Machine tab stays current on fleet page ${pageKey}`);
  assertEqual(stateInfo.stripCurrent.length, 0, `workspace strip carries a current tab on fleet page ${pageKey}`);
  assertEqual(stateInfo.stripPresent, false, `workspace strip is mounted on fleet page ${pageKey}`);
  assertEqual(stateInfo.titleTag, 'H1', `one h1[data-lf-page-title] for fleet ${pageKey}`);
  assertEqual(stateInfo.title, title, `fleet page title for ${pageKey}`);
  assert(
    stateInfo.breadcrumb !== null && stateInfo.breadcrumb.includes(title),
    `fleet breadcrumb for ${pageKey} carries the surface: ${JSON.stringify(stateInfo.breadcrumb)}`
  );
  return stateInfo;
}

async function clickRailTab(page, tab) {
  await page.locator(`aside.lf-rail [data-lf-tab="${tab}"]`).first().click();
}

async function clickFleet(page, pageKey) {
  await page.locator(`aside.lf-rail [data-lf-fleet="${pageKey}"]`).first().click();
}

async function readXtermText(page) {
  return page.evaluate(() => {
    const rows = [...document.querySelectorAll('.term-host .xterm-rows, [data-lf-tab-body="terminal"] .xterm-rows')];
    return rows.map((row) => row.textContent ?? '').join('\n');
  });
}

async function waitForXtermMarker(page, marker, timeoutMs = 20_000) {
  await waitForCondition(async () => (await readXtermText(page)).includes(marker), {
    timeoutMs: wait(timeoutMs),
    interval: 150,
    label: `xterm rendering marker ${marker}`
  });
}

async function openTerminalAndReadMarker(page, state, marker) {
  const newSession = page.getByRole('button', { name: 'New session', exact: true });
  await newSession.waitFor({ state: 'visible', timeout: wait(15_000) });
  const before = state.mcp.created.length;
  await newSession.click();
  await page.locator('.term-host .xterm, [data-lf-tab-body="terminal"] .xterm').first().waitFor({ state: 'visible', timeout: wait(15_000) });
  await waitForCondition(() => state.mcp.created.length > before, { timeoutMs: wait(10_000), label: 'terminal.create on /api/local/mcp' });
  const created = state.mcp.created[state.mcp.created.length - 1];
  assertEqual(created.args.kind, 'pty', 'terminal.create kind');
  // Focus xterm and type the marker; the fixture pty echoes it and the page reads it via terminal.read.
  await page.locator('.term-host .xterm, [data-lf-tab-body="terminal"] .xterm').first().click();
  await page.keyboard.type(marker, { delay: 15 });
  await waitForCondition(
    () => writtenBySession(state, created.id).includes(marker),
    { timeoutMs: wait(15_000), label: `marker reaching terminal.write on ${created.id}` }
  );
  await waitForXtermMarker(page, marker, 20_000);
  return created;
}

async function closeDialog(page, label = 'dialog') {
  const visible = () => page.locator('[role="dialog"]:visible').count();
  if ((await visible()) === 0) return;
  await page.keyboard.press('Escape');
  try {
    await waitForCondition(async () => (await visible()) === 0, { timeoutMs: wait(2_500), interval: 100, label: `${label} closed by Escape` });
    return;
  } catch {
    /* try an explicit close control */
  }
  for (const name of ['Close', 'Done', 'Cancel', 'Dismiss', '×']) {
    const button = page.locator('[role="dialog"]:visible').getByRole('button', { name, exact: true });
    if ((await button.count()) > 0) {
      await button.first().click();
      try {
        await waitForCondition(async () => (await visible()) === 0, { timeoutMs: wait(2_500), interval: 100, label: `${label} closed` });
        return;
      } catch {
        /* next candidate */
      }
    }
  }
  throw new Error(`${label}: could not close the dialog (Escape did nothing and no Close control matched)`);
}

async function readLocalStorage(page) {
  return page.evaluate(() => {
    const values = {};
    try {
      for (let index = 0; index < localStorage.length; index += 1) {
        const key = localStorage.key(index);
        if (key) values[key] = localStorage.getItem(key);
      }
    } catch {
      /* blocked store */
    }
    return values;
  });
}

function clickTabExpectation(evidence, tab) {
  evidence.tabsVisited.push(tab);
}

// ---------- fixture leg runner ---------------------------------------------------------------

async function runFixtureLeg(browser, html, name, setup, body) {
  const state = createState();
  if (setup.group) {
    state.group.mode = setup.group.mode ?? 'not_joined';
    state.group.role = setup.group.role ?? 'admin';
    state.group.otherOnline = setup.group.otherOnline === true;
    state.group.fleetMode = setup.group.fleetMode ?? 'healthy';
    state.group.auditMode = setup.group.auditMode ?? 'healthy';
  }
  const fixture = await startFixture(html, state);
  const listeners = createListeners();
  const evidence = { leg: name, base: fixture.base, markers: {}, screenshots: [], checks: [] };
  let context = null;
  let page = null;
  try {
    context = await browser.newContext({
      viewport: { width: 1200, height: 800 },
      locale: 'en-US',
      colorScheme: 'light',
      forcedColors: 'none',
      reducedMotion: 'no-preference'
    });
    const storage = typeof setup.initStorage === 'function' ? setup.initStorage(state) : setup.initStorage ?? {};
    await installProbes(context, storage);
    page = await context.newPage();
    page.setDefaultTimeout(wait(30_000));
    page.setDefaultNavigationTimeout(wait(30_000));
    attachListeners(page, listeners);
    state.page = page;
    await body({ page, context, fixture, state, listeners, evidence });
    evidence.passed = true;
    return { passed: true, evidence, state, listeners };
  } catch (error) {
    const message = String(error?.message ?? error);
    const failure = { leg: name, phase: state.phase, message, at: new Date().toISOString() };
    try {
      failure.url = page.url();
      failure.shell = await shellState(page);
      failure.hash = await page.evaluate(() => location.hash);
      failure.bodyText = (await bodyText(page)).slice(0, 4000);
      failure.screenshot = path.join(OUT, `failure-${name}.png`);
      await page.screenshot({ path: failure.screenshot });
    } catch {
      /* the page may be gone */
    }
    jsonWrite(path.join(OUT, `failure-${name}.json`), {
      ...failure,
      requests: state.requests.map((request) => ({
        method: request.method,
        path: request.path,
        search: request.search,
        status: request.status,
        body: request.body.slice(0, 300)
      })),
      refusals: state.refusals,
      mcpCalls: state.mcp.calls.map((call) => ({ name: call.name, args: call.args })),
      consoleErrors: listeners.consoleErrors,
      pageErrors: listeners.pageErrors,
      requestFailures: listeners.requestFailures
    });
    evidence.passed = false;
    evidence.failure = failure;
    return { passed: false, evidence, failure, state, listeners };
  } finally {
    if (context) await context.close().catch(() => {});
    await fixture.close().catch(() => {});
  }
}

// ---------- the local leg --------------------------------------------------------------------

async function runLocalLeg(browser, html) {
  return runFixtureLeg(browser, html, 'local', { group: { mode: 'not_joined' } }, async ({ page, context, fixture, state, listeners, evidence }) => {
    const shot = async (file) => {
      const filePath = path.join(OUT, file);
      await page.screenshot({ path: filePath });
      evidence.screenshots.push(filePath);
    };

    // --- onboarding: first run, no login wall, no cookie, not joined -------------------------
    state.phase = 'local:onboarding';
    await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
    await waitForShell(page, { onboarding: 'true' }, 30_000);
    await page.locator('[data-lf-onboarding]').waitFor({ state: 'visible', timeout: wait(15_000) });
    await waitForCondition(() => state.group.statusCalls >= 1, { timeoutMs: wait(8_000), label: 'not-joined /api/group/status read' });
    assert(state.group.statusCalls <= 3, `the not-joined status read spun (${state.group.statusCalls} calls)`);
    const onboardingText = normalize(await page.locator('[data-lf-onboarding]').innerText());
    assert(onboardingText.includes('This machine is ready'), `onboarding h1 copy missing: ${JSON.stringify(onboardingText.slice(0, 200))}`);
    const onboardingH1 = await page.locator('[data-lf-onboarding] h1').allInnerTexts();
    assert(onboardingH1.length === 1, `onboarding expected one h1, found ${onboardingH1.length}`);
    assertEqual(normalize(onboardingH1[0]), 'This machine is ready', 'onboarding h1');
    const onboardingButtons = await page
      .locator('[data-lf-onboarding] button')
      .evaluateAll((elements) => elements.filter((el) => el.getClientRects().length > 0).map((el) => (el.textContent ?? '').replace(/\s+/g, ' ').trim()));
    assertEqual(onboardingButtons.join(' | '), 'Use this machine only | Create a group | Join a group', 'onboarding choices');
    assertEqual(await page.locator('nav[aria-label="Fleet"]').count(), 0, 'Fleet nav while onboarding');
    await assertNoFleetNav(page, 'onboarding');
    await assertNoLoginWall(page, 'onboarding');
    await assertNoReadingFleet(page);
    await assertSkipLink(page, 'onboarding');
    await page.screenshot({ path: path.join(OUT, 'local-onboarding.png') });
    evidence.screenshots.push(path.join(OUT, 'local-onboarding.png'));
    evidence.onboarding = { h1: 'This machine is ready', choices: onboardingButtons, groupState: 'local', statusCalls: state.group.statusCalls };
    step('onboarding: "This machine is ready", three choices, no login wall, no Fleet nav');

    // --- Use this machine only -> local shell -------------------------------------------------
    state.phase = 'local:enter';
    await page.locator('[data-lf-onboarding]').getByRole('button', { name: 'Use this machine only', exact: true }).click();
    await waitForShell(page, { onboarding: 'false', groupState: 'local' }, 20_000);
    await assertTabActive(page, 'terminal');
    await page.getByRole('button', { name: 'New session', exact: true }).waitFor({ state: 'visible', timeout: wait(15_000) });
    const storageAfterUse = await readLocalStorage(page);
    assertEqual(storageAfterUse['summrise.local.onboarded'], '1', 'summrise.local.onboarded after Use this machine only');
    assertEqual(storageAfterUse['summrise.local.route'], '#machine/this/terminal', 'summrise.local.route after Use this machine only');
    const chip = await chipText(page);
    assertEqual(chip, 'Local only', 'local-only group chip');
    const footer = normalize(await page.locator('[data-lf-rail-footer]').innerText());
    assert(/Not in a group/i.test(footer), `local-only rail footer says: ${JSON.stringify(footer)}`);
    assert(/Create or join/i.test(footer), `local-only rail footer offers Create or join: ${JSON.stringify(footer)}`);
    const topbar = await page.evaluate(() => {
      const text = (selector) => {
        const el = document.querySelector(selector);
        return el ? (el.textContent ?? '').replace(/\s+/g, ' ').trim() : null;
      };
      const avatar = document.querySelector('[data-lf-avatar]');
      const selectorEl = document.querySelector('[data-lf-machine-selector]');
      return {
        breadcrumb: text('[data-lf-breadcrumb]'),
        status: text('[data-lf-status]'),
        avatarLabel: avatar ? avatar.getAttribute('aria-label') : null,
        selectorValue: selectorEl ? selectorEl.value : null,
        selectorLabel: selectorEl ? selectorEl.getAttribute('aria-label') : null,
        selectorOptions: selectorEl
          ? [...selectorEl.options].map((option) => ({ value: option.value, label: (option.textContent ?? '').replace(/\s+/g, ' ').trim() }))
          : []
      };
    });
    assert(
      topbar.breadcrumb !== null && topbar.breadcrumb.includes(HOSTNAME) && topbar.breadcrumb.includes('Terminal'),
      `topbar breadcrumb is not "<machine> / Terminal": ${JSON.stringify(topbar.breadcrumb)}`
    );
    assert(topbar.status !== null && topbar.status.length > 0, 'topbar status pill is missing');
    assertEqual(topbar.avatarLabel, 'Account menu', 'avatar accessible label');
    assertEqual(topbar.selectorLabel, 'Machine', 'machine selector accessible label');
    assertEqual(topbar.selectorValue, 'this', 'machine selector value');
    assert(
      topbar.selectorOptions.some((option) => option.value === 'this' && option.label.includes(HOSTNAME)),
      `machine selector options do not name this machine: ${JSON.stringify(topbar.selectorOptions)}`
    );
    assertEqual(await page.locator('body').innerText().then((text) => /All machines|No machine|Alerts off/.test(text)), false, 'old topbar trio copy is present');

    const tabs = await readTabs(page);
    assertEqual(tabs.railTabs.map((entry) => entry.key).join(','), TAB_ORDER.join(','), 'rail Machine tabs');
    assertEqual(tabs.railTabs.map((entry) => entry.label).join(','), TAB_ORDER.map((tab) => TAB_LABELS[tab]).join(','), 'rail Machine tab labels');
    assertEqual(tabs.stripTabs.map((entry) => entry.key).join(','), TAB_ORDER.join(','), 'tab strip Machine tabs');
    assertEqual(tabs.stripTabs.map((entry) => entry.label).join(','), TAB_ORDER.map((tab) => TAB_LABELS[tab]).join(','), 'tab strip labels');
    assertEqual(tabs.stripPresent, true, 'tab strip present');
    evidence.shell = { chip, footer, breadcrumb: topbar.breadcrumb, status: topbar.status, selector: topbar.selectorOptions, railTabs: tabs.railTabs, stripTabs: tabs.stripTabs };
    await assertNoFleetNav(page, 'local shell');
    await assertNoLoginWall(page, 'local shell');
    await assertNoReadingFleet(page);
    await assertSkipLink(page, 'local shell');
    await page.screenshot({ path: path.join(OUT, 'local-terminal.png') });
    evidence.screenshots.push(path.join(OUT, 'local-terminal.png'));
    step('local shell: six Machine tabs in rail and strip, group chip "Local only", no Fleet nav');
    await assertNarrowRailNames(page, 'local shell');

    // --- visit all six tabs -------------------------------------------------------------------
    const titles = {};
    for (const tab of TAB_ORDER) {
      state.phase = `local:tab:${tab}`;
      await clickRailTab(page, tab);
      const info = await assertTabActive(page, tab);
      titles[tab] = info.title;
      const storedRoute = await page.evaluate(() => localStorage.getItem('summrise.local.route'));
      assertEqual(storedRoute, `#machine/this/${tab}`, `remembered route after clicking ${tab}`);
      await assertNoBusy(page, `tab ${tab}`);
      if (tab === 'terminal') {
        await page.getByRole('button', { name: 'New session', exact: true }).waitFor({ state: 'visible', timeout: wait(10_000) });
      } else if (tab === 'files') {
        await waitForCondition(async () => (await bodyText(page)).includes('notes.txt'), { timeoutMs: wait(12_000), interval: 150, label: 'Files tab listing notes.txt from files.list' });
      } else if (tab === 'runs') {
        await waitForCondition(async () => (await bodyText(page)).includes('lf-gate-run'), { timeoutMs: wait(12_000), interval: 150, label: 'Runs tab showing the fixture run' });
      } else if (tab === 'tools') {
        await waitForCondition(() => state.mcp.methods.some((entry) => entry.method === 'tools/list'), {
          timeoutMs: wait(12_000),
          interval: 150,
          label: 'Tools tab tools/list over /api/local/mcp'
        });
        await waitForCondition(async () => (await bodyText(page)).includes('terminal.create'), { timeoutMs: wait(12_000), interval: 150, label: 'Tools tab showing tools/list catalogue' });
      } else if (tab === 'machine') {
        await waitForCondition(async () => {
          const text = await bodyText(page);
          return text.includes(HOSTNAME) || text.includes(RELEASE_VERSION);
        }, { timeoutMs: wait(12_000), interval: 150, label: 'Machine tab showing this machine facts' });
      } else if (tab === 'screen') {
        await waitForCondition(async () => (await bodyText(page)).length > 20, { timeoutMs: wait(12_000), interval: 150, label: 'Screen tab content' });
      }
      if (tab === 'files') {
        await page.screenshot({ path: path.join(OUT, 'local-files.png') });
        evidence.screenshots.push(path.join(OUT, 'local-files.png'));
      }
      step(`tab ${tab}: active in rail + strip, hash #machine/this/${tab}, body rendered`);
    }
    evidence.tabs = { visited: [...TAB_ORDER], titles };
    evidence.localUmbrella = {
      txnBegins: state.mcp.calls.filter((call) => call.name === 'txn.begin').map((call) => call.args),
      requiredCalls: state.mcp.calls.filter((call) => REQUIRED_NO_SESSION.has(call.name)).map((call) => ({ name: call.name, hasTxn: typeof call.args.txn === 'string' })),
      filesList: state.mcp.calls.some((call) => call.name === 'files.list'),
      runsList: state.mcp.calls.some((call) => call.name === 'runs.list'),
      toolsList: state.mcp.methods.some((entry) => entry.method === 'tools/list'),
      screenCapture: state.mcp.calls.some((call) => call.name === 'screen.capture')
    };
    assert(evidence.localUmbrella.runsList, 'the Runs tab never read runs.list over /api/local/mcp');
    assert(evidence.localUmbrella.filesList, 'the Files tab never read files.list over /api/local/mcp');
    assert(evidence.localUmbrella.toolsList, 'the Tools tab never read tools/list over /api/local/mcp');

    // --- Terminal: open a pty and read a typed marker via POST /api/local/mcp -----------------
    state.phase = 'local:terminal';
    await clickRailTab(page, 'terminal');
    await assertTabActive(page, 'terminal');
    const created = await openTerminalAndReadMarker(page, state, MARKER);
    const sessionId = created.id;
    const readCalls = state.mcp.calls.filter((call) => call.name === 'terminal.read' && String(call.args.id) === sessionId);
    const writeCalls = state.mcp.calls.filter((call) => call.name === 'terminal.write' && String(call.args.id) === sessionId);
    const createCalls = state.mcp.calls.filter((call) => call.name === 'terminal.create');
    assert(createCalls.length >= 1, 'the Terminal never called terminal.create');
    assert(writtenBySession(state, sessionId).includes(MARKER), 'the marker never reached terminal.write');
    assert(readCalls.length >= 1, 'the Terminal never polled terminal.read');
    assert(state.mcp.echoAt !== null, 'the fixture never echoed the marker');
    assert(
      readCalls.some((call) => call.at >= state.mcp.echoAt),
      'no terminal.read followed the marker echo'
    );
    const sessionTxn = workingSessionTxn(state, sessionId);
    assert(sessionTxn !== null, `the pty ${sessionId} has no working session transaction at the end of the read`);
    const postPaths = [...new Set(state.requests.filter((request) => request.path === '/api/local/mcp').map((request) => request.path))];
    assertEqual(postPaths.join(','), '/api/local/mcp', 'local MCP request paths');
    const localMcpPosts = state.requests.filter((request) => request.path === '/api/local/mcp');
    assert(localMcpPosts.length >= 4, `expected multiple raw JSON-RPC posts to /api/local/mcp, saw ${localMcpPosts.length}`);
    assert(localMcpPosts.every((request) => request.status === 200), `non-200 /api/local/mcp post(s): ${localMcpPosts.map((request) => request.status).join(',')}`);
    assertEqual(state.mcp.envelopeViolations.length, 0, 'hub envelope keys in /api/local/mcp bodies');
    assertEqual(state.mcp.authHeaderViolations.length, 0, 'credential headers on /api/local/mcp');
    assert(
      state.mcp.posts.every((post) => post.body && post.body.jsonrpc === '2.0' && typeof post.body.method === 'string'),
      'a /api/local/mcp body was not raw JSON-RPC 2.0'
    );
    assert(
      state.mcp.posts.every((post) => (post.headers.contentType ?? '').includes('application/json')),
      'a /api/local/mcp post was not application/json'
    );
    assert(
      state.mcp.posts.every((post) => !post.headers.cookiePresent),
      'a /api/local/mcp post carried a Cookie header'
    );
    evidence.terminal = {
      marker: MARKER,
      sessionId,
      create: { args: created.args, calls: createCalls.length },
      writeCalls: writeCalls.length,
      readCalls: readCalls.length,
      sessionTxn,
      xtermMarker: (await readXtermText(page)).includes(MARKER),
      posts: state.mcp.posts.length,
      mcpToolCalls: state.mcp.calls.map((call) => call.name)
    };
    assert(
      !state.requests.some((request) => /^\/terminal\//.test(request.path)),
      'the local Terminal requested the hub terminal stream route'
    );
    await page.screenshot({ path: path.join(OUT, 'local-terminal.png') });
    evidence.screenshots.push(path.join(OUT, 'local-terminal.png'));
    step(`Terminal: opened ${sessionId}, typed ${MARKER}, read it back through POST /api/local/mcp`);

    // --- avatar menu -> MCP access card (local endpoint, no operator token) --------------------
    state.phase = 'local:mcp-card';
    await page.locator('[data-lf-avatar]').click();
    const mcpItem = page.getByRole('menuitem', { name: 'MCP access' }).or(page.getByRole('button', { name: 'MCP access' }));
    await mcpItem.first().waitFor({ state: 'visible', timeout: wait(8_000) });
    await mcpItem.first().click();
    const mcpDialog = page.locator('[role="dialog"]:visible').filter({ hasText: /MCP|mcp/ }).first();
    await mcpDialog.waitFor({ state: 'visible', timeout: wait(8_000) });
    const mcpCard = normalize(await mcpDialog.innerText());
    assert(mcpCard.includes('/mcp'), `MCP access card does not name /mcp: ${JSON.stringify(mcpCard.slice(0, 300))}`);
    assert(/\/mcp\/all/.test(mcpCard), `MCP access card does not name /mcp/all: ${JSON.stringify(mcpCard.slice(0, 300))}`);
    assert(!/console\.saisi\.online/i.test(mcpCard), 'MCP access card names console.saisi.online');
    assert(!/operator token/i.test(mcpCard), 'MCP access card talks about an operator token');
    await page.screenshot({ path: path.join(OUT, 'local-mcp-access.png') });
    evidence.screenshots.push(path.join(OUT, 'local-mcp-access.png'));
    evidence.mcpCard = { text: mcpCard.slice(0, 600), hasLocalEndpoint: mcpCard.includes('/mcp'), hasGroupEndpoint: /\/mcp\/all/.test(mcpCard) };
    await closeDialog(page, 'MCP access dialog');
    step('MCP access card: local /mcp + /mcp/all names, no console origin, no operator token');

    // --- not-joined group panel -----------------------------------------------------------------
    state.phase = 'local:group-panel';
    // The not-joined group chip is a button now (the old topbar "Create or join group" button is
    // gone); the rail footer carries the same door.
    await page.locator('[data-lf-group-chip]').first().click();
    const groupPanel = page.locator('[data-lf-group-panel]');
    await groupPanel.waitFor({ state: 'visible', timeout: wait(8_000) });
    const groupPanelText = normalize(await groupPanel.innerText());
    const panelDialog = page.locator('[role="dialog"]:visible').first();
    assertEqual(await panelDialog.getAttribute('aria-label'), 'Create or join a group', 'not-joined group panel dialog label');
    assert(/Create a group/i.test(groupPanelText) && /Join a group/i.test(groupPanelText), `not-joined group panel copy missing: ${JSON.stringify(groupPanelText.slice(0, 300))}`);
    const createButton = groupPanel.getByRole('button', { name: 'Create a group', exact: true });
    const joinButton = groupPanel.getByRole('button', { name: 'Join a group', exact: true });
    assert((await createButton.count()) >= 1, 'not-joined group panel has no "Create a group" button');
    assert((await joinButton.count()) >= 1, 'not-joined group panel has no "Join a group" button');
    await page.screenshot({ path: path.join(OUT, 'local-group-panel.png') });
    evidence.screenshots.push(path.join(OUT, 'local-group-panel.png'));
    evidence.notJoinedPanel = { text: groupPanelText.slice(0, 400), create: true, join: true };
    await closeDialog(page, 'not-joined group panel');
    assertEqual(state.group.statusCalls <= 3, true, `status read spun to ${state.group.statusCalls} calls`);
    step('not-joined group panel: Create a group / Join a group, no Fleet');

    // --- remembered route: reload with no hash restores the last page --------------------------
    state.phase = 'local:remember';
    await clickRailTab(page, 'files');
    await assertTabActive(page, 'files');
    await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
    await waitForShell(page, { onboarding: 'false', groupState: 'local' }, 20_000);
    await assertTabActive(page, 'files');
    evidence.rememberedRoute = '#machine/this/files';
    step('remembered route: a no-hash load restores #machine/this/files');

    // --- legacy hashes (design 3.2) -----------------------------------------------------------
    state.phase = 'local:legacy';
    const legacy = [];
    for (const [source, expected] of [
      ['#home', '#machine/this/terminal'],
      ['#device/files', '#machine/this/files'],
      ['#fleet/overview', '#machine/this/terminal'],
      ['#capabilities', '#machine/this/tools']
    ]) {
      await page.goto(`${fixture.base}/${source}`, { waitUntil: 'domcontentloaded' });
      await waitForShell(page, { onboarding: 'false', groupState: 'local' }, 20_000);
      await waitForHash(page, expected);
      legacy.push({ source, expected, hash: await page.evaluate(() => location.hash) });
    }
    evidence.legacy = legacy;
    await assertTabActive(page, 'tools');
    step('legacy hashes: #home/#device/files/#fleet/overview/#capabilities settle to the local routes');

    // --- final local-only guarantees ------------------------------------------------------------
    state.phase = 'local:assertions';
    assertForbiddenRequests(state.requests, LOCAL_ONLY_FORBIDDEN, 'local-only');
    await assertNoFleetNav(page, 'local-only final');
    await assertNoLoginWall(page, 'local-only final');
    await assertNoReadingFleet(page);
    await assertNoOperatorCookie(page, context, listeners, state, 'local-only');
    await assertNoExternalRequests(page, listeners, state, fixture.base, 'local-only');
    assertPageClean({ listeners, state, label: 'local-only', allowedRefusals: EXPECTED_LOCAL_REFUSALS });
    assertEqual(state.group.fleetCalls, 0, 'local-only /api/group/fleet calls');
    assertEqual(state.group.auditCalls, 0, 'local-only /api/group/audit calls');
    assertEqual(state.group.tokenCalls, 0, 'local-only /api/group/tokens calls');
    evidence.group = {
      mode: 'not_joined',
      statusCalls: state.group.statusCalls,
      fleetCalls: state.group.fleetCalls,
      auditCalls: state.group.auditCalls,
      tokenCalls: state.group.tokenCalls,
      chip,
      footer,
      fleetNav: false
    };
    evidence.network = {
      requests: [...new Set(state.requests.map((request) => `${request.method} ${request.path}${request.search}`))].sort(),
      refusals: state.refusals.map(normalizeRefusal),
      localMcpPosts: localMcpPosts.length,
      externalRequests: [],
      consoleOriginRequests: []
    };
    evidence.storage = await readLocalStorage(page);
    step('local-only checks: no /fleet or other hub read, no cookie, no login wall, no console origin');
  });
}

// ---------- the unreachable leg --------------------------------------------------------------

async function runUnreachableLeg(browser, html) {
  return runFixtureLeg(
    browser,
    html,
    'unreachable',
    {
      group: { mode: 'hang', role: 'admin', fleetMode: 'healthy' },
      initStorage: (state) => ({
        'summrise.local.onboarded': '1',
        'summrise.local.group': JSON.stringify(cachedGroupInfo(state, 'admin'))
      })
    },
    async ({ page, context, fixture, state, listeners, evidence }) => {
      // page-local's group read bound is 5 s (GROUP_REQUEST_MS); allow boot/render slack on top,
      // but stay well below "never became unreachable".
      const UNREACHABLE_BOUND_MS = 10_500;
      state.phase = 'unreachable:boot';
      await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
      await waitForShell(page, { onboarding: 'false', groupState: 'unreachable' }, 30_000);
      const statusAt = state.group.statusAt;
      assert(statusAt !== null, 'the page never asked /api/group/status on the unreachable boot');
      const unreachableMs = Date.now() - statusAt;
      assert(
        unreachableMs <= UNREACHABLE_BOUND_MS,
        `the page stayed in the group checking state for ${unreachableMs} ms after /api/group/status (bound is 5 s; allowed ${UNREACHABLE_BOUND_MS} ms)`
      );
      assert(state.group.statusCalls <= 6, `the hanging status read spun (${state.group.statusCalls} calls)`);
      const chip = await chipText(page);
      assert(/unreachable/i.test(chip), `unreachable group chip says: ${JSON.stringify(chip)}`);
      const statusPill = normalize(await page.locator('[data-lf-status]').innerText());
      assert(/offline/i.test(statusPill), `unreachable status pill says: ${JSON.stringify(statusPill)}`);
      const footer = normalize(await page.locator('[data-lf-rail-footer]').innerText());
      assert(footer.includes(`Group: ${GROUP_NAME}`), `unreachable footer lost the cached group name: ${JSON.stringify(footer)}`);
      assert(/cached info/i.test(footer), `unreachable footer does not say cached info: ${JSON.stringify(footer)}`);
      assert(footer.includes(GROUP_ADDRESS), `unreachable footer lost the cached group address: ${JSON.stringify(footer)}`);
      // Cached facts keep the Fleet nav (cached group info stays on the page), but no group read
      // runs while the host is unreachable: Fleet pages draw an explicit error + Retry instead.
      const tabs = await readTabs(page);
      assertEqual(tabs.fleet.map((entry) => entry.key).join(','), FLEET_ORDER.join(','), 'Fleet nav from the cached group while unreachable');
      assertEqual(state.group.fleetCalls, 0, 'fleet reads ran while unreachable (they must wait for the host)');
      assertEqual(state.group.auditCalls, 0, 'audit reads ran while unreachable (they must wait for the host)');
      await assertNoLoginWall(page, 'unreachable');
      await assertNoReadingFleet(page);
      await assertNoBusy(page, 'unreachable');
      await page.screenshot({ path: path.join(OUT, 'unreachable-cached.png') });
      evidence.screenshots.push(path.join(OUT, 'unreachable-cached.png'));
      step(`unreachable: left checking in ${unreachableMs} ms; cached group keeps chip/footer/Fleet nav, zero group reads`);

      // Local tabs are unaffected: Terminal still opens a pty and reads a marker through /api/local/mcp.
      state.phase = 'unreachable:local-tab';
      await clickRailTab(page, 'terminal');
      // With cached group facts the machine page wears the machine name (joined-context title),
      // not "This machine".
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      const created = await openTerminalAndReadMarker(page, state, MARKER_UNREACHABLE);
      evidence.localTabWhileUnreachable = {
        sessionId: created.id,
        marker: MARKER_UNREACHABLE,
        xterm: (await readXtermText(page)).includes(MARKER_UNREACHABLE)
      };
      step(`unreachable: local Terminal opened ${created.id} and read ${MARKER_UNREACHABLE} while the group host hung`);

      // Fleet Overview against the dead host: an explicit error + Retry, always bounded, never a spinner.
      state.phase = 'unreachable:fleet';
      await clickFleet(page, 'overview');
      await assertFleetActive(page, 'overview');
      const fleetError = page.locator('[data-lf-fleet-error]');
      await waitForCondition(async () => (await fleetError.count()) > 0 && (await fleetError.first().isVisible()), {
        timeoutMs: wait(10_000),
        interval: 150,
        label: 'Fleet error + Retry while the host is unreachable'
      });
      const fleetErrorText = normalize(await fleetError.first().innerText());
      assert(/not answering|host/i.test(fleetErrorText), `unreachable Fleet error sentence: ${JSON.stringify(fleetErrorText)}`);
      const fleetRetry = fleetError.first().getByRole('button', { name: 'Retry', exact: true });
      assert((await fleetRetry.count()) >= 1, `unreachable Fleet error has no Retry: ${JSON.stringify(fleetErrorText)}`);
      assertEqual(state.group.fleetCalls, 0, 'a Fleet read ran while unreachable');
      assert(!/Reading the fleet/i.test(await bodyText(page)), 'unreachable Fleet shows "Reading the fleet"');
      await page.screenshot({ path: path.join(OUT, 'unreachable-fleet-error.png') });
      evidence.screenshots.push(path.join(OUT, 'unreachable-fleet-error.png'));
      evidence.fleetError = { text: fleetErrorText.slice(0, 400), retry: true, fleetCalls: 0 };
      step('unreachable: Fleet Overview shows the host error + Retry with zero fleet reads');

      // The group panel shows the cached facts plus the error and Retry; the host comes back and
      // Retry recovers the whole page (status -> joined -> Fleet reads resume).
      state.phase = 'unreachable:group-panel';
      await page.locator('[data-lf-group-chip]').click();
      const panel = page.locator('[data-lf-group-panel]');
      await panel.waitFor({ state: 'visible', timeout: wait(8_000) });
      const panelText = normalize(await panel.innerText());
      const groupError = panel.locator('[data-lf-group-error]');
      assert((await groupError.count()) >= 1, `unreachable group panel has no error block: ${JSON.stringify(panelText.slice(0, 300))}`);
      const errorText = normalize(await groupError.first().innerText());
      assert(/did not answer|could not/i.test(errorText), `unreachable group panel error sentence: ${JSON.stringify(errorText)}`);
      const statusRetry = groupError.first().getByRole('button', { name: 'Retry', exact: true });
      assert((await statusRetry.count()) >= 1, `unreachable group panel has no Retry: ${JSON.stringify(errorText)}`);
      const cachedId = normalize(await panel.locator('[data-lf-group-id]').first().innerText());
      const cachedAddress = normalize(await panel.locator('[data-lf-group-address]').first().innerText());
      assert(cachedId.includes(GROUP_ID), `cached group panel lost the group id: ${JSON.stringify(cachedId)}`);
      assert(cachedAddress.includes(GROUP_ADDRESS), `cached group panel lost the group address: ${JSON.stringify(cachedAddress)}`);
      assert(/Group address/i.test(panelText), `cached group panel does not label the address as the group address: ${JSON.stringify(panelText.slice(0, 300))}`);
      const addMachine = panel.getByRole('button', { name: 'Add machine', exact: true });
      assertEqual(await addMachine.first().isEnabled(), false, 'an unreachable group panel lets the admin press Add machine');
      await page.screenshot({ path: path.join(OUT, 'unreachable-group-panel.png') });
      evidence.screenshots.push(path.join(OUT, 'unreachable-group-panel.png'));
      state.group.mode = 'joined';
      state.group.fleetMode = 'healthy';
      await statusRetry.first().click();
      await waitForCondition(
        async () => {
          const errors = await panel.locator('[data-lf-group-error]').count();
          const text = normalize(await panel.innerText());
          return errors === 0 && /Online/.test(text) && text.includes(OTHER_NAME);
        },
        { timeoutMs: wait(12_000), interval: 200, label: 'group panel recovery after Retry' }
      );
      await closeDialog(page, 'recovered group panel');
      await waitForShell(page, { onboarding: 'false', groupState: 'joined' }, 15_000);
      const recoveredChip = await chipText(page);
      assertEqual(recoveredChip, 'Group: home', 'recovered group chip');
      await waitForCondition(async () => (await fleetError.count()) === 0 && (await bodyText(page)).includes(OTHER_NAME), {
        timeoutMs: wait(12_000),
        interval: 200,
        label: 'Fleet Overview recovery after the group rejoined'
      });
      assert(state.group.fleetCalls >= 1, 'Fleet reads did not resume after recovery');
      await page.screenshot({ path: path.join(OUT, 'unreachable-recovered.png') });
      evidence.screenshots.push(path.join(OUT, 'unreachable-recovered.png'));
      evidence.recovery = { chip: recoveredChip, statusCalls: state.group.statusCalls, fleetCalls: state.group.fleetCalls, machinesShown: OTHER_NAME };
      step('unreachable: panel Retry recovered the group; the cached error cleared and Fleet data resumed');

      state.phase = 'unreachable:assertions';
      assertForbiddenRequests(state.requests, HUB_LEGACY_FORBIDDEN, 'unreachable');
      await assertNoLoginWall(page, 'unreachable final');
      await assertNoOperatorCookie(page, context, listeners, state, 'unreachable');
      await assertNoExternalRequests(page, listeners, state, fixture.base, 'unreachable');
      assertPageClean({
        listeners,
        state,
        label: 'unreachable',
        allowedRefusals: EXPECTED_BOOT_REFUSALS,
        allowedFailedPaths: ['/api/group/status'],
        resourceErrorSlack: 1
      });
      evidence.bounded = { unreachableMs, statusCalls: state.group.statusCalls, fleetCalls: state.group.fleetCalls, readingFleet: 0 };
      evidence.network = {
        requests: [...new Set(state.requests.map((request) => `${request.method} ${request.path}${request.search}`))].sort(),
        refusals: state.refusals.map(normalizeRefusal),
        failedPaths: [...new Set(listeners.requestFailures.map((failure) => failure.path))],
        externalRequests: [],
        consoleOriginRequests: []
      };
    }
  );
}

// ---------- the join leg ----------------------------------------------------------------------

async function runJoinLeg(browser, html) {
  return runFixtureLeg(
    browser,
    html,
    'join',
    { group: { mode: 'not_joined', role: 'member' } },
    async ({ page, context, fixture, state, listeners, evidence }) => {
      state.phase = 'join:onboarding';
      await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
      await waitForShell(page, { onboarding: 'true' }, 30_000);
      await page.locator('[data-lf-onboarding]').waitFor({ state: 'visible', timeout: wait(15_000) });
      await waitForCondition(() => state.group.statusCalls >= 1, { timeoutMs: wait(8_000), label: 'not-joined /api/group/status read' });
      await assertNoLoginWall(page, 'join onboarding');
      await assertSkipLink(page, 'join onboarding');
      await page.locator('[data-lf-onboarding]').getByRole('button', { name: 'Join a group', exact: true }).click();

      // --- the join form: group address (64-hex peer id), never a private IP:port ----------------
      state.phase = 'join:form';
      const panel = page.locator('[data-lf-group-panel]');
      await panel.waitFor({ state: 'visible', timeout: wait(8_000) });
      const dialog = page.locator('[role="dialog"]:visible').first();
      assertEqual(await dialog.getAttribute('aria-label'), 'Create or join a group', 'join panel dialog label');
      const formText = normalize(await panel.innerText());
      assert(/Group address/i.test(formText), `join panel does not name the group address: ${JSON.stringify(formText.slice(0, 400))}`);
      assert(/64-character peer id/i.test(formText), `join panel does not explain the 64-character peer id: ${JSON.stringify(formText.slice(0, 400))}`);
      assert(!/Host private address|private address/i.test(formText), `join panel still asks for a private address: ${JSON.stringify(formText.slice(0, 400))}`);
      assert(!/100\.\d+\.\d+\.\d+/.test(formText), `join panel still shows an IP address placeholder: ${JSON.stringify(formText.slice(0, 400))}`);
      const addressInput = panel.getByLabel('Group address', { exact: true });
      assertEqual(await addressInput.count(), 1, 'join panel "Group address" input count');
      const placeholder = (await addressInput.getAttribute('placeholder')) ?? '';
      assert(/64-character/i.test(placeholder), `join address placeholder is not the group address: ${JSON.stringify(placeholder)}`);
      const codeInput = panel.getByLabel('One-time code', { exact: true });
      assert((await codeInput.count()) === 1, 'join panel "One-time code" input missing');
      await page.screenshot({ path: path.join(OUT, 'join-panel.png') });
      evidence.screenshots.push(path.join(OUT, 'join-panel.png'));
      evidence.joinForm = { label: 'Group address', placeholder, help: /64-character peer id/i.test(formText) };
      step('join: the address field is labelled as the group address (64-character peer id), not a private IP:port');

      // --- an IP:port is refused locally with truthful copy and nothing is posted -----------------
      state.phase = 'join:invalid';
      await addressInput.fill('100.64.0.9:7420');
      await codeInput.fill(JOIN_CODE);
      await panel.getByRole('button', { name: 'Join a group', exact: true }).click();
      await waitForCondition(async () => (await panel.locator('[data-lf-group-error]').count()) > 0, {
        timeoutMs: wait(8_000),
        interval: 150,
        label: 'client-side group address validation error'
      });
      const invalidText = normalize(await panel.locator('[data-lf-group-error]').first().innerText());
      assert(/64-character peer id/i.test(invalidText), `invalid address error does not name the group address: ${JSON.stringify(invalidText)}`);
      assert(/IP address or port is not a group address/i.test(invalidText), `invalid address error does not refuse an IP:port: ${JSON.stringify(invalidText)}`);
      assert(/Nothing was sent/i.test(invalidText), `invalid address error does not say nothing was sent: ${JSON.stringify(invalidText)}`);
      assertEqual(state.group.joinBodies.length, 0, 'an IP:port address still posted /api/group/join');
      assert(!state.group.actionCalls.includes('join'), 'an IP:port address still reached the join action');
      await page.screenshot({ path: path.join(OUT, 'join-invalid-address.png') });
      evidence.screenshots.push(path.join(OUT, 'join-invalid-address.png'));
      evidence.joinInvalid = { error: invalidText, posted: state.group.joinBodies.length };
      step('join: an IP:port is refused locally with a truthful group-address error and no request');

      // --- a valid group address posts exactly {host_peer_id, code} and joins as a member ---------
      state.phase = 'join:submit';
      await addressInput.fill(GROUP_ADDRESS);
      await panel.getByRole('button', { name: 'Join a group', exact: true }).click();
      await waitForCondition(() => state.group.joinBodies.length >= 1, {
        timeoutMs: wait(10_000),
        interval: 150,
        label: 'POST /api/group/join with the group address'
      });
      const body = state.group.joinBodies[0];
      assertEqual(Object.keys(body).sort().join(','), 'code,host_peer_id', 'join request body keys');
      assertEqual(body.host_peer_id, GROUP_ADDRESS, 'join request host_peer_id');
      assertEqual(body.code, JOIN_CODE, 'join request code');
      assert(!('host' in body), `join request still sends the old host field: ${JSON.stringify(body)}`);
      await waitForShell(page, { onboarding: 'false', groupState: 'joined' }, 15_000);
      await assertFleetActive(page, 'overview');
      const chip = await chipText(page);
      assertEqual(chip, 'Group: home', 'joined-by-join group chip');
      const footer = normalize(await page.locator('[data-lf-rail-footer]').innerText());
      assert(footer.includes(`Group address: ${GROUP_ADDRESS}`), `joined footer lost the group address: ${JSON.stringify(footer)}`);
      assert(/Member · 2 machines/i.test(footer), `joined-by-join footer role/members: ${JSON.stringify(footer)}`);
      await waitForCondition(async () => (await bodyText(page)).includes(OTHER_NAME), {
        timeoutMs: wait(12_000),
        interval: 150,
        label: 'Fleet Overview after joining'
      });
      await assertNoLoginWall(page, 'join shell');
      await assertNoReadingFleet(page);
      await assertSkipLink(page, 'join shell');
      await page.screenshot({ path: path.join(OUT, 'join-overview.png') });
      evidence.screenshots.push(path.join(OUT, 'join-overview.png'));
      step('join: a valid address posts {host_peer_id, code}, becomes a member and lands on Fleet Overview');

      // --- the joined panel shows the group address from the status answer ------------------------
      state.phase = 'join:panel';
      await page.locator('[data-lf-group-chip]').click();
      const groupDialog = page.locator('[role="dialog"]:visible').first();
      await groupDialog.waitFor({ state: 'visible', timeout: wait(8_000) });
      const groupPanel = groupDialog.locator('[data-lf-group-panel]');
      await groupPanel.waitFor({ state: 'visible', timeout: wait(8_000) });
      const groupPanelText = normalize(await groupPanel.innerText());
      const address = normalize(await groupPanel.locator('[data-lf-group-address]').first().innerText());
      const addressLabel = await groupPanel.evaluate((el) => {
        const row = [...el.querySelectorAll('dl.lf-facts > div')].find((entry) => entry.querySelector('[data-lf-group-address]') !== null);
        return row?.querySelector('dt')?.textContent?.replace(/\s+/g, ' ').trim() ?? null;
      });
      assertEqual(address, GROUP_ADDRESS, 'join panel group address');
      assertEqual(addressLabel, 'Group address', 'join panel group address row label');
      assert(!/Host private address|private address/i.test(groupPanelText), 'join panel still asks for a private address');
      assert(groupPanelText.includes(GROUP_NAME), `join panel lost the group name: ${JSON.stringify(groupPanelText.slice(0, 300))}`);
      assert(/Member/i.test(await groupPanel.locator('[data-lf-group-role]').first().innerText()), 'join panel role is not Member');
      const memberListText = normalize(await groupPanel.locator('[data-lf-member-list]').first().innerText());
      assert(memberListText.includes(HOSTNAME) && memberListText.includes(OTHER_NAME), `join panel member list: ${JSON.stringify(memberListText.slice(0, 300))}`);
      await page.screenshot({ path: path.join(OUT, 'join-group-panel.png') });
      evidence.screenshots.push(path.join(OUT, 'join-group-panel.png'));
      evidence.joinPanel = { address, addressLabel, role: 'member', members: memberListText.slice(0, 200) };
      await closeDialog(page, 'join group panel');
      // Strict per-nav-group aria-current after the join as well (Fleet page, then a machine tab).
      await assertFleetActive(page, 'overview');
      await clickRailTab(page, 'terminal');
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      step('join: the joined panel shows the group address from the status answer; aria-current stays one per nav group');

      // --- final assertions --------------------------------------------------------------------
      state.phase = 'join:assertions';
      assertForbiddenRequests(state.requests, HUB_LEGACY_FORBIDDEN, 'join');
      await assertNoLoginWall(page, 'join final');
      await assertNoReadingFleet(page);
      await assertNoOperatorCookie(page, context, listeners, state, 'join');
      await assertNoExternalRequests(page, listeners, state, fixture.base, 'join');
      assertPageClean({ listeners, state, label: 'join', allowedRefusals: EXPECTED_LOCAL_REFUSALS });
      evidence.join = { body, chip, footer, address, addressLabel, statusCalls: state.group.statusCalls };
      evidence.network = {
        requests: [...new Set(state.requests.map((request) => `${request.method} ${request.path}${request.search}`))].sort(),
        refusals: state.refusals.map(normalizeRefusal),
        externalRequests: [],
        consoleOriginRequests: []
      };
    }
  );
}

// ---------- the host-down (200 {joined:true, reachable:false}) leg ----------------------------

async function runHostDownLeg(browser, html) {
  return runFixtureLeg(
    browser,
    html,
    'host-down',
    {
      group: { mode: 'host_down', role: 'admin', fleetMode: 'healthy', auditMode: 'healthy' },
      initStorage: { 'summrise.local.onboarded': '1' }
    },
    async ({ page, context, fixture, state, listeners, evidence }) => {
      // No local cache is seeded: the cached facts must come from the reachable:false status
      // answer (name, group address, role, MCP endpoints).
      state.phase = 'host-down:boot';
      await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
      await waitForShell(page, { onboarding: 'false', groupState: 'unreachable' }, 30_000);
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      assert(state.group.statusCalls >= 1, 'the page never asked /api/group/status on the host-down boot');
      assert(state.group.statusCalls <= 3, `the host-down status read spun (${state.group.statusCalls} calls)`);
      const refreshMs = Number(await page.locator('[data-lf-shell]').getAttribute('data-lf-status-refresh-ms'));
      assert(refreshMs >= 15_000 && refreshMs <= 30_000, `status refresh interval is not in the 15-30 s window: ${refreshMs}`);
      const chip = await chipText(page);
      assert(/unreachable/i.test(chip), `host-down group chip says: ${JSON.stringify(chip)}`);
      const statusPill = normalize(await page.locator('[data-lf-status]').innerText());
      assert(/offline/i.test(statusPill), `host-down status pill says: ${JSON.stringify(statusPill)}`);
      const footer = normalize(await page.locator('[data-lf-rail-footer]').innerText());
      assert(footer.includes(`Group: ${GROUP_NAME}`), `host-down footer lost the cached group name: ${JSON.stringify(footer)}`);
      assert(footer.includes(`Group address: ${GROUP_ADDRESS}`), `host-down footer lost the cached group address: ${JSON.stringify(footer)}`);
      assert(/cached info/i.test(footer), `host-down footer does not say cached info: ${JSON.stringify(footer)}`);
      const tabs = await readTabs(page);
      assertEqual(tabs.fleet.map((entry) => entry.key).join(','), FLEET_ORDER.join(','), 'Fleet nav from reachable:false cached facts');
      assertEqual(state.group.fleetCalls, 0, 'fleet reads ran on the host-down boot (they must wait for the host)');
      assertEqual(state.group.auditCalls, 0, 'audit reads ran on the host-down boot (they must wait for the host)');
      // Machine tab: explicit host-down error + Retry; local tabs keep working.
      const banner = page.locator('[data-lf-host-down="true"]');
      await banner.waitFor({ state: 'visible', timeout: wait(8_000) });
      const bannerText = normalize(await banner.innerText());
      assert(/not answering right now/i.test(bannerText), `host-down banner sentence: ${JSON.stringify(bannerText)}`);
      assert((await banner.getByRole('button', { name: 'Retry', exact: true }).count()) >= 1, 'host-down banner has no Retry');
      await page.getByRole('button', { name: 'New session', exact: true }).waitFor({ state: 'visible', timeout: wait(15_000) });
      await assertNoLoginWall(page, 'host-down boot');
      await assertNoReadingFleet(page);
      await assertNoBusy(page, 'host-down boot');
      await page.screenshot({ path: path.join(OUT, 'host-down-banner.png') });
      evidence.screenshots.push(path.join(OUT, 'host-down-banner.png'));
      step(`host-down: boot from 200 {joined:true, reachable:false} is unreachable with returned cached facts (${refreshMs} ms refresh), zero Fleet reads`);

      // --- group panel: the facts the status answer carried (no local cache was seeded) -----------
      state.phase = 'host-down:panel';
      await page.locator('[data-lf-group-chip]').click();
      const dialog = page.locator('[role="dialog"]:visible').first();
      await dialog.waitFor({ state: 'visible', timeout: wait(8_000) });
      const panel = dialog.locator('[data-lf-group-panel]');
      await panel.waitFor({ state: 'visible', timeout: wait(8_000) });
      const panelText = normalize(await panel.innerText());
      const groupError = panel.locator('[data-lf-group-error]');
      await waitForCondition(async () => (await groupError.count()) > 0, {
        timeoutMs: wait(8_000),
        interval: 150,
        label: 'host-down group panel error + Retry'
      });
      const errorText = normalize(await groupError.first().innerText());
      assert(/did not answer/i.test(errorText), `host-down group panel error sentence: ${JSON.stringify(errorText)}`);
      assert((await groupError.first().getByRole('button', { name: 'Retry', exact: true }).count()) >= 1, 'host-down group panel error has no Retry');
      const panelAddress = normalize(await panel.locator('[data-lf-group-address]').first().innerText());
      const panelId = normalize(await panel.locator('[data-lf-group-id]').first().innerText());
      const panelRole = normalize(await panel.locator('[data-lf-group-role]').first().innerText());
      const panelMembers = normalize(await panel.locator('[data-lf-group-members]').first().innerText());
      assertEqual(panelAddress, GROUP_ADDRESS, 'host-down panel group address from the status answer');
      assertEqual(panelId, '—', 'host-down panel invents a group id the status answer did not carry');
      assert(/Admin/i.test(panelRole), `host-down panel role: ${JSON.stringify(panelRole)}`);
      assert(/0 machines/i.test(panelMembers), `host-down panel member summary: ${JSON.stringify(panelMembers)}`);
      assert(/did not list this group.s members/i.test(panelText), `host-down panel invents members: ${JSON.stringify(panelText.slice(0, 300))}`);
      assert(/Group address/i.test(panelText), `host-down panel does not label the group address: ${JSON.stringify(panelText.slice(0, 300))}`);
      assert(!/Host private address|private address/i.test(panelText), 'host-down panel asks for a private address');
      assertEqual(await panel.getByRole('button', { name: 'Add machine', exact: true }).isEnabled(), false, 'host-down panel lets the admin press Add machine');
      assertEqual(await panel.getByRole('button', { name: 'Leave group', exact: true }).isEnabled(), false, 'host-down panel lets the admin press Leave group');
      await page.screenshot({ path: path.join(OUT, 'host-down-group-panel.png') });
      evidence.screenshots.push(path.join(OUT, 'host-down-group-panel.png'));
      evidence.hostDownPanel = { address: panelAddress, id: panelId, role: panelRole, members: panelMembers, error: errorText };
      await closeDialog(page, 'host-down group panel');
      step('host-down: the panel shows the cached facts the reachable:false status carried, with an explicit error and Retry');

      // --- Fleet page: explicit error + Retry, no live read --------------------------------------
      state.phase = 'host-down:fleet';
      await clickFleet(page, 'overview');
      await assertFleetActive(page, 'overview');
      const fleetError = page.locator('[data-lf-fleet-error="true"]');
      await waitForCondition(async () => (await fleetError.count()) > 0 && (await fleetError.first().isVisible()), {
        timeoutMs: wait(10_000),
        interval: 150,
        label: 'host-down Fleet error + Retry'
      });
      const fleetErrorText = normalize(await fleetError.first().innerText());
      assert(/The group host is not answering right now\./i.test(fleetErrorText), `host-down Fleet error sentence: ${JSON.stringify(fleetErrorText)}`);
      assert(!/not answering right now \(/i.test(fleetErrorText), `reachable:false Fleet error added a failure parenthetical: ${JSON.stringify(fleetErrorText)}`);
      assertEqual(state.group.fleetCalls, 0, 'a Fleet read ran while the host was down');
      assertEqual(state.group.auditCalls, 0, 'an audit read ran while the host was down');
      await page.screenshot({ path: path.join(OUT, 'host-down-fleet-error.png') });
      evidence.screenshots.push(path.join(OUT, 'host-down-fleet-error.png'));
      step('host-down: Fleet Overview shows the host error + Retry with zero Fleet reads');

      // --- Retry while the host is still down: refresh status, stay unreachable, no Fleet reads ---
      state.phase = 'host-down:retry-down';
      const statusBeforeRetry = state.group.statusCalls;
      await fleetError.first().getByRole('button', { name: 'Retry', exact: true }).click();
      await waitForCondition(() => state.group.statusCalls > statusBeforeRetry, {
        timeoutMs: wait(10_000),
        interval: 100,
        label: 'Retry re-reading /api/group/status while the host is down'
      });
      await waitForCondition(
        async () => {
          const button = fleetError.first().getByRole('button', { name: 'Retry', exact: true });
          return (await fleetError.count()) > 0 && (await button.count()) > 0 && (await button.isEnabled());
        },
        { timeoutMs: wait(10_000), interval: 150, label: 'host-down Retry button ready again' }
      );
      await waitForShell(page, { onboarding: 'false', groupState: 'unreachable' }, 10_000);
      assertEqual(state.group.fleetCalls, 0, 'a Fleet read ran after Retry while the host was still down');
      assertEqual(state.group.auditCalls, 0, 'an audit read ran after Retry while the host was still down');
      assert((await fleetError.count()) > 0, 'the host-down Fleet error disappeared while the host was still down');
      step('host-down: Retry refreshes status, stays unreachable and still reads no Fleet data while the host is down');

      // --- the host returns: Retry recovers and Fleet reads resume --------------------------------
      state.phase = 'host-down:recover';
      state.group.mode = 'joined';
      const statusBeforeRecover = state.group.statusCalls;
      await fleetError.first().getByRole('button', { name: 'Retry', exact: true }).click();
      await waitForShell(page, { onboarding: 'false', groupState: 'joined' }, 15_000);
      await waitForCondition(async () => (await fleetError.count()) === 0 && (await bodyText(page)).includes(OTHER_NAME), {
        timeoutMs: wait(12_000),
        interval: 150,
        label: 'Fleet Overview recovery after the host returned'
      });
      assert(state.group.statusCalls > statusBeforeRecover, 'the recovery Retry did not re-read /api/group/status');
      assert(state.group.fleetCalls >= 1, 'Fleet reads did not resume after the host returned');
      assert(state.group.auditCalls >= 1, 'audit reads did not resume after the host returned');
      const recoveredChip = await chipText(page);
      assertEqual(recoveredChip, 'Group: home', 'recovered group chip after host-down');
      const recoveredFooter = normalize(await page.locator('[data-lf-rail-footer]').innerText());
      assert(recoveredFooter.includes(`Group address: ${GROUP_ADDRESS}`), `recovered footer lost the group address: ${JSON.stringify(recoveredFooter)}`);
      assert(/\bAdmin\b/.test(recoveredFooter), `recovered footer lost the admin role: ${JSON.stringify(recoveredFooter)}`);
      assert(/2 machines/i.test(recoveredFooter), `recovered footer lost the member count: ${JSON.stringify(recoveredFooter)}`);
      await page.screenshot({ path: path.join(OUT, 'host-down-recovered.png') });
      evidence.screenshots.push(path.join(OUT, 'host-down-recovered.png'));
      step('host-down: Retry recovered the group and Fleet reads resumed');

      // --- the host goes down while the page stays open: the focus refresh flips it, no Retry -----
      state.phase = 'host-down:focus';
      const statusBeforeFocus = state.group.statusCalls;
      const fleetBeforeFocus = state.group.fleetCalls;
      const auditBeforeFocus = state.group.auditCalls;
      state.group.mode = 'host_down';
      await page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await waitForShell(page, { onboarding: 'false', groupState: 'unreachable' }, 15_000);
      await waitForCondition(() => state.group.statusCalls > statusBeforeFocus, {
        timeoutMs: wait(8_000),
        interval: 100,
        label: 'focus refresh reading /api/group/status'
      });
      assertEqual(state.group.fleetCalls, fleetBeforeFocus, 'Fleet reads ran after the host went down on the focus refresh');
      assertEqual(state.group.auditCalls, auditBeforeFocus, 'audit reads ran after the host went down on the focus refresh');
      const downChip = await chipText(page);
      assert(/unreachable/i.test(downChip), `focus-refresh group chip says: ${JSON.stringify(downChip)}`);
      // The page was on Fleet Overview when the host went down: the cached group keeps the Fleet
      // nav current and the page draws its error + Retry again.
      await assertFleetActive(page, 'overview');
      await waitForCondition(async () => (await fleetError.count()) > 0 && (await fleetError.first().isVisible()), {
        timeoutMs: wait(10_000),
        interval: 150,
        label: 'host-down Fleet error after the focus refresh'
      });
      assert((await fleetError.first().getByRole('button', { name: 'Retry', exact: true }).count()) >= 1, 'focus-refresh host-down error has no Retry');
      // The page's own cache (written while joined) fills the id and member list the proxy's
      // reachable:false answer omits; the returned name/address/role stay authoritative.
      await page.locator('[data-lf-group-chip]').click();
      const downDialog = page.locator('[role="dialog"]:visible').first();
      await downDialog.waitFor({ state: 'visible', timeout: wait(8_000) });
      const downPanel = downDialog.locator('[data-lf-group-panel]');
      await downPanel.waitFor({ state: 'visible', timeout: wait(8_000) });
      const downAddress = normalize(await downPanel.locator('[data-lf-group-address]').first().innerText());
      const downId = normalize(await downPanel.locator('[data-lf-group-id]').first().innerText());
      const downMembers = normalize(await downPanel.locator('[data-lf-member-list]').innerText());
      assertEqual(downAddress, GROUP_ADDRESS, 'focus-refresh host-down group address');
      assert(downId.includes(GROUP_ID), `focus-refresh host-down panel lost the cached group id: ${JSON.stringify(downId)}`);
      assert(downMembers.includes(HOSTNAME) && downMembers.includes(OTHER_NAME), `focus-refresh host-down panel lost the cached members: ${JSON.stringify(downMembers.slice(0, 300))}`);
      await page.screenshot({ path: path.join(OUT, 'host-down-focus-panel.png') });
      evidence.screenshots.push(path.join(OUT, 'host-down-focus-panel.png'));
      await closeDialog(page, 'host-down focus panel');
      // A machine tab still works with the cached facts while the host is down.
      await clickRailTab(page, 'terminal');
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      await banner.waitFor({ state: 'visible', timeout: wait(8_000) });
      await page.getByRole('button', { name: 'New session', exact: true }).waitFor({ state: 'visible', timeout: wait(15_000) });
      step('host-down: a window-focus refresh flipped the open page to unreachable with cached facts and no manual Retry');

      // --- final assertions ----------------------------------------------------------------------
      state.phase = 'host-down:assertions';
      assertForbiddenRequests(state.requests, HUB_LEGACY_FORBIDDEN, 'host-down');
      await assertNoLoginWall(page, 'host-down final');
      await assertNoReadingFleet(page);
      await assertNoOperatorCookie(page, context, listeners, state, 'host-down');
      await assertNoExternalRequests(page, listeners, state, fixture.base, 'host-down');
      assertPageClean({ listeners, state, label: 'host-down', allowedRefusals: EXPECTED_BOOT_REFUSALS });
      evidence.hostDown = {
        refreshMs,
        statusCalls: state.group.statusCalls,
        fleetCalls: state.group.fleetCalls,
        auditCalls: state.group.auditCalls,
        focusFlipped: true,
        fleetReadsWhileDown: 0,
        cachedAddress: downAddress,
        cachedId: downId
      };
      evidence.network = {
        requests: [...new Set(state.requests.map((request) => `${request.method} ${request.path}${request.search}`))].sort(),
        refusals: state.refusals.map(normalizeRefusal),
        externalRequests: [],
        consoleOriginRequests: []
      };
    }
  );
}

// ---------- the fleet-error leg ----------------------------------------------------------------

async function runFleetErrorLeg(browser, html) {
  return runFixtureLeg(
    browser,
    html,
    'fleet-error',
    {
      group: { mode: 'joined', role: 'admin', fleetMode: 'hang', auditMode: 'healthy' },
      initStorage: { 'summrise.local.onboarded': '1' }
    },
    async ({ page, context, fixture, state, listeners, evidence }) => {
      const FLEET_ERROR_BOUND_MS = 10_500; // page-local's group read bound is 5 s; allow render slack
      state.phase = 'fleet-error:boot';
      await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
      await waitForShell(page, { onboarding: 'false', groupState: 'joined' }, 30_000);
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      await waitForCondition(() => state.group.fleetCalls >= 1, { timeoutMs: wait(8_000), label: 'fleet read started' });
      const fleetAt = state.group.fleetAt;

      state.phase = 'fleet-error:overview';
      await clickFleet(page, 'overview');
      await assertFleetActive(page, 'overview');
      const errorBlock = page.locator('[data-lf-fleet-error]');
      try {
        await waitForCondition(async () => (await errorBlock.count()) > 0 && (await errorBlock.first().isVisible()), {
          timeoutMs: wait(15_000),
          interval: 150,
          label: 'Fleet error + Retry for a hanging /api/group/fleet'
        });
      } catch (error) {
        const text = await bodyText(page);
        throw new Error(`${error.message}; page text: ${JSON.stringify(text.slice(0, 400))}`);
      }
      const fleetErrorMs = Date.now() - fleetAt;
      assert(
        fleetErrorMs <= FLEET_ERROR_BOUND_MS,
        `Fleet Overview showed its error ${fleetErrorMs} ms after /api/group/fleet (bound is 5 s; allowed ${FLEET_ERROR_BOUND_MS} ms)`
      );
      const errorText = normalize(await errorBlock.first().innerText());
      assert(/could not read this fleet|group service/i.test(errorText), `Fleet error sentence: ${JSON.stringify(errorText)}`);
      const retry = errorBlock.first().getByRole('button', { name: 'Retry', exact: true });
      assert((await retry.count()) >= 1, `Fleet error block has no Retry: ${JSON.stringify(errorText)}`);
      assert(!/Reading the fleet/i.test(await bodyText(page)), 'Fleet error state shows "Reading the fleet"');
      await page.screenshot({ path: path.join(OUT, 'fleet-error.png') });
      evidence.screenshots.push(path.join(OUT, 'fleet-error.png'));
      evidence.fleetError = {
        ms: fleetErrorMs,
        text: errorText.slice(0, 400),
        retry: true,
        machinesShownBeforeRecovery: (await bodyText(page)).includes(OTHER_NAME)
      };
      step(`fleet-error: explicit error + Retry appeared ${fleetErrorMs} ms after the hanging fleet read`);

      state.phase = 'fleet-error:recover';
      state.group.fleetMode = 'healthy';
      await retry.first().click();
      await waitForCondition(async () => (await errorBlock.count()) === 0 && (await bodyText(page)).includes(OTHER_NAME), {
        timeoutMs: wait(15_000),
        interval: 200,
        label: 'Fleet Overview recovery after Retry'
      });
      assert(state.group.fleetCalls >= 2, `Retry did not re-read /api/group/fleet (calls=${state.group.fleetCalls})`);
      await page.screenshot({ path: path.join(OUT, 'fleet-recovered.png') });
      evidence.screenshots.push(path.join(OUT, 'fleet-recovered.png'));
      evidence.recovery = { fleetCalls: state.group.fleetCalls, machinesShown: OTHER_NAME };
      step('fleet-error: Retry recovered the Overview once the host answered');

      state.phase = 'fleet-error:assertions';
      assertForbiddenRequests(state.requests, HUB_LEGACY_FORBIDDEN, 'fleet-error');
      await assertNoLoginWall(page, 'fleet-error final');
      await assertNoReadingFleet(page);
      await assertNoOperatorCookie(page, context, listeners, state, 'fleet-error');
      await assertNoExternalRequests(page, listeners, state, fixture.base, 'fleet-error');
      assertPageClean({
        listeners,
        state,
        label: 'fleet-error',
        allowedRefusals: EXPECTED_BOOT_REFUSALS,
        allowedFailedPaths: ['/api/group/fleet'],
        resourceErrorSlack: 1
      });
      evidence.bounded = { fleetErrorMs, fleetCalls: state.group.fleetCalls, readingFleet: 0 };
    }
  );
}

// ---------- the group-remote leg (tool call to another group machine) -------------------------

async function runGroupRemoteLeg(browser, html) {
  return runFixtureLeg(
    browser,
    html,
    'group-remote',
    { group: { mode: 'joined', role: 'admin', otherOnline: true }, initStorage: { 'summrise.local.onboarded': '1' } },
    async ({ page, context, fixture, state, listeners, evidence }) => {
      const localMcp = () => state.requests.filter((request) => request.path === '/api/local/mcp');
      const groupMcp = () => state.requests.filter((request) => request.path === '/api/group/mcp');
      const localToolCalls = (name) => state.mcp.calls.filter((call) => call.name === name);
      const shot = async (file) => {
        const filePath = path.join(OUT, file);
        await page.screenshot({ path: filePath });
        evidence.screenshots.push(filePath);
      };

      // --- join the group, on this machine's Terminal -------------------------------------------
      state.phase = 'group-remote:boot';
      await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
      await waitForShell(page, { onboarding: 'false', groupState: 'joined' }, 30_000);
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      await waitForCondition(() => state.group.fleetCalls >= 1, {
        timeoutMs: wait(10_000),
        interval: 150,
        label: 'Fleet read for the machine selector'
      });
      const localTerminalProbe = await waitForCondition(
        () => state.mcp.calls.some((call) => call.name === 'terminal.list'),
        { timeoutMs: wait(12_000), interval: 150, label: 'local Terminal terminal.list probe over /api/local/mcp' }
      );
      assert(localTerminalProbe, 'the local Terminal never probed terminal.list over /api/local/mcp');
      // The selector lists this machine and the other group machine; the other one is online in
      // this leg so its tabs may call tools.
      await waitForCondition(async () => (await page.locator('[data-lf-machine-selector] option').allTextContents()).includes(OTHER_NAME), {
        timeoutMs: wait(10_000),
        interval: 150,
        label: 'other group machine in the machine selector'
      });
      const options = await page
        .locator('[data-lf-machine-selector] option')
        .evaluateAll((elements) => elements.map((el) => ({ value: el.value, label: (el.textContent ?? '').trim() })));
      assert(
        options.some((option) => option.value === OTHER_MACHINE_KEY && option.label === OTHER_NAME),
        `machine selector does not offer the other group machine: ${JSON.stringify(options)}`
      );
      assertEqual(await page.locator('[data-lf-machine-selector]').inputValue(), 'this', 'machine selector starts on this machine');
      await assertNoLoginWall(page, 'group-remote boot');
      await assertNoReadingFleet(page);
      const localPostsBeforeSelect = localMcp().length;
      const localCallsBeforeSelect = state.mcp.calls.length;
      assertEqual(localToolCalls('files.list').length, 0, 'the local Files tab listed files before the remote flow');
      step('group-remote: booted joined; the selector offers the other group machine next to this machine');

      // --- select the other group machine ---------------------------------------------------------
      state.phase = 'group-remote:select-other';
      await page.locator('[data-lf-machine-selector]').selectOption({ label: OTHER_NAME });
      await waitForHash(page, `#machine/${OTHER_MACHINE_KEY}/terminal`);
      // Strict per-nav-group aria-current with the remote machine selected: the rail Machine nav
      // and the workspace strip both mark Terminal; no Fleet button is current.
      const remoteTerminalTab = await assertTabActive(page, 'terminal', { title: OTHER_NAME, machine: OTHER_MACHINE_KEY });
      assertEqual(remoteTerminalTab.breadcrumb, `${OTHER_NAME} / Terminal`, 'remote Terminal breadcrumb');
      assertEqual(await page.locator('[data-lf-machine-selector]').inputValue(), OTHER_MACHINE_KEY, 'machine selector value for the remote machine');
      const remoteNote = normalize(await page.locator('.lf-remote-note').innerText());
      assert(remoteNote.includes(OTHER_NAME) && /Online/i.test(remoteNote), `remote machine note: ${JSON.stringify(remoteNote)}`);
      // The remote Terminal's own session probe goes through the group proxy as well, with the
      // remote machine's device id; nothing local runs once the remote machine is selected.
      await waitForCondition(
        () => state.group.mcpCalls.some((call) => call.deviceId === OTHER_DEVICE_ID && call.name === 'terminal.list'),
        { timeoutMs: wait(12_000), interval: 150, label: 'remote Terminal terminal.list probe over /api/group/mcp' }
      );
      assertEqual(localMcp().length, localPostsBeforeSelect, 'a /api/local/mcp post ran after selecting the remote machine on its Terminal');
      assertEqual(state.mcp.calls.length, localCallsBeforeSelect, 'a local tool call ran after selecting the remote machine on its Terminal');
      await shot('group-remote-terminal.png');
      step(`group-remote: ${OTHER_NAME} selected; its Terminal probe went through /api/group/mcp and aria-current stays one per nav group`);

      // --- Files on the remote machine: files.list through POST /api/group/mcp -------------------
      state.phase = 'group-remote:files';
      await clickRailTab(page, 'files');
      await waitForHash(page, `#machine/${OTHER_MACHINE_KEY}/files`);
      const remoteFilesTab = await assertTabActive(page, 'files', { title: OTHER_NAME, machine: OTHER_MACHINE_KEY });
      assertEqual(remoteFilesTab.breadcrumb, `${OTHER_NAME} / Files`, 'remote Files breadcrumb');
      await waitForCondition(
        () => state.group.mcpCalls.some((call) => call.deviceId === OTHER_DEVICE_ID && call.name === 'files.list'),
        { timeoutMs: wait(12_000), interval: 150, label: 'files.list over /api/group/mcp' }
      );
      await waitForCondition(async () => (await bodyText(page)).includes('notes.txt'), {
        timeoutMs: wait(12_000),
        interval: 150,
        label: 'remote Files tab rendering the fixture listing'
      });
      // Every /api/group/mcp request is a same-origin POST carrying a body the fixture accepted.
      const groupPosts = groupMcp();
      const groupWire = listeners.requests.filter((request) => request.path === '/api/group/mcp');
      assert(groupPosts.length >= 1, 'no /api/group/mcp request was made for the remote machine');
      assertEqual(groupWire.length, groupPosts.length, 'recorded /api/group/mcp requests vs wire listeners');
      for (const request of groupWire) {
        assertEqual(request.method, 'POST', 'remote MCP request method');
        assertEqual(request.origin, fixture.base, `remote MCP request origin (${request.path})`);
      }
      assertEqual(state.group.mcpRejected.length, 0, `the fixture rejected /api/group/mcp bodies: ${JSON.stringify(state.group.mcpRejected)}`);
      assert(state.group.actionCalls.includes('mcp'), 'the fixture never recorded the group mcp action');
      // The remote files.list: {device_id: OTHER_DEVICE_ID, request: {jsonrpc, id, method, params}}.
      const remoteFiles = state.group.mcpBodies.filter(
        (body) => body.request && body.request.params && body.request.params.name === 'files.list'
      );
      assert(remoteFiles.length >= 1, `no files.list body on /api/group/mcp: ${JSON.stringify(state.group.mcpCalls)}`);
      for (const body of remoteFiles) {
        assertEqual(body.device_id, OTHER_DEVICE_ID, 'remote files.list device_id');
        assertEqual(Object.keys(body).sort().join(','), 'device_id,request', `remote files.list body keys: ${JSON.stringify(body)}`);
        assertEqual(body.request.jsonrpc, '2.0', 'remote files.list request.jsonrpc');
        assertEqual(body.request.method, 'tools/call', 'remote files.list request.method');
        assertEqual(body.request.params.name, 'files.list', 'remote files.list request.params.name');
        assertEqual(typeof body.request.id, 'number', 'remote files.list request.id');
        assert(
          body.request.params.arguments !== null && typeof body.request.params.arguments === 'object',
          `remote files.list request.params.arguments: ${JSON.stringify(body.request.params.arguments)}`
        );
      }
      // Same request, different door: the remote read never touched /api/local/mcp, and no local
      // files.list happened while the remote machine was selected.
      assertEqual(localToolCalls('files.list').length, 0, 'files.list leaked to /api/local/mcp while the remote machine was selected');
      assertEqual(localMcp().length, localPostsBeforeSelect, 'a /api/local/mcp post ran while the remote machine was selected');
      assertEqual(state.mcp.calls.length, localCallsBeforeSelect, 'a local tool call ran while the remote machine was selected');
      assert(
        state.group.mcpBodies.every((body) => body.device_id === OTHER_DEVICE_ID),
        `a /api/group/mcp body named a device other than the selected remote machine: ${JSON.stringify(state.group.mcpBodies.map((body) => body.device_id))}`
      );
      await shot('group-remote-files.png');
      evidence.groupRemote = {
        selected: { name: OTHER_NAME, id: OTHER_DEVICE_ID, key: OTHER_MACHINE_KEY },
        selectorOptions: options,
        groupMcpPosts: groupPosts.length,
        groupCalls: state.group.mcpCalls.map((call) => ({ deviceId: call.deviceId, method: call.method, name: call.name, poll: call.poll })),
        remoteFilesBody: remoteFiles[0],
        renderedListing: 'notes.txt',
        localMcpDuringRemote: localMcp().length - localPostsBeforeSelect
      };
      step('group-remote: remote Files read files.list via POST /api/group/mcp {device_id: OTHER, request: JSON-RPC} and rendered it');

      // --- select this machine back: Files reads through /api/local/mcp again ---------------------
      state.phase = 'group-remote:back-to-this';
      const backAt = Date.now();
      const groupCallsAtBack = state.group.mcpCalls.length;
      const localFilesBeforeBack = localToolCalls('files.list').length;
      await page.locator('[data-lf-machine-selector]').selectOption('this');
      await waitForHash(page, '#machine/this/files');
      const backTab = await assertTabActive(page, 'files', { title: HOSTNAME });
      assertEqual(backTab.breadcrumb, `${HOSTNAME} / Files`, 'back-to-this Files breadcrumb');
      assertEqual(await page.locator('[data-lf-machine-selector]').inputValue(), 'this', 'machine selector value back on this machine');
      await waitForCondition(() => state.mcp.calls.some((call) => call.name === 'files.list'), {
        timeoutMs: wait(12_000),
        interval: 150,
        label: 'files.list over /api/local/mcp after selecting this machine back'
      });
      await waitForCondition(async () => (await bodyText(page)).includes('notes.txt'), {
        timeoutMs: wait(12_000),
        interval: 150,
        label: 'this machine Files tab rendering the fixture listing'
      });
      assert(
        localToolCalls('files.list').length > localFilesBeforeBack,
        'the local machine did not read files.list over /api/local/mcp after selecting this machine back'
      );
      assert(localMcp().some((request) => request.at >= backAt), 'no /api/local/mcp request ran after selecting this machine back');
      // The remote machine is no longer being called for data: any group post after the switch is
      // only the hidden-session cleanup on the remote machine, never another files.list.
      const groupAfterBack = state.group.mcpCalls.slice(groupCallsAtBack);
      for (const call of groupAfterBack) {
        assertEqual(call.deviceId, OTHER_DEVICE_ID, `a group call after switching back targeted ${call.deviceId} instead of the remote machine`);
        assert(call.name !== 'files.list', `a remote files.list ran after switching back to this machine: ${JSON.stringify(call)}`);
      }
      assertEqual(state.group.mcpRejected.length, 0, `the fixture rejected /api/group/mcp bodies: ${JSON.stringify(state.group.mcpRejected)}`);
      assert(
        state.group.mcpBodies.every((body) => body.device_id === OTHER_DEVICE_ID),
        `a /api/group/mcp body named a device other than the remote machine: ${JSON.stringify(state.group.mcpBodies.map((body) => body.device_id))}`
      );
      await shot('group-remote-back-this.png');
      evidence.groupRemoteBack = {
        selector: 'this',
        localFilesListCalls: localToolCalls('files.list').length,
        localMcpPosts: localMcp().length,
        groupCallsAfterBack: groupAfterBack.map((call) => ({ deviceId: call.deviceId, name: call.name }))
      };
      step('group-remote: selecting this machine back read Files via /api/local/mcp; no remote files.list ran again');

      // --- final assertions ------------------------------------------------------------------------
      state.phase = 'group-remote:assertions';
      assertForbiddenRequests(state.requests, HUB_LEGACY_FORBIDDEN, 'group-remote');
      await assertNoLoginWall(page, 'group-remote final');
      await assertNoReadingFleet(page);
      await assertNoOperatorCookie(page, context, listeners, state, 'group-remote');
      await assertNoExternalRequests(page, listeners, state, fixture.base, 'group-remote');
      assertPageClean({ listeners, state, label: 'group-remote', allowedRefusals: EXPECTED_BOOT_REFUSALS });
      const finalGroupWire = listeners.requests.filter((request) => request.path === '/api/group/mcp');
      const finalGroupState = groupMcp();
      assertEqual(finalGroupWire.length, finalGroupState.length, 'final /api/group/mcp requests vs wire listeners');
      evidence.network = {
        requests: [...new Set(state.requests.map((request) => `${request.method} ${request.path}${request.search}`))].sort(),
        refusals: state.refusals.map(normalizeRefusal),
        groupMcpRequests: finalGroupState.map((request, index) => ({
          path: request.path,
          origin: finalGroupWire[index]?.origin ?? null,
          method: request.method,
          body: request.body.slice(0, 400)
        })),
        localMcpRequests: localMcp().map((request) => request.body.slice(0, 400)),
        localMcpPosts: localMcp().length,
        externalRequests: [],
        consoleOriginRequests: []
      };
    }
  );
}

// ---------- the joined legs (admin / member) --------------------------------------------------

const ADMIN_PANEL_ACTIONS = ['Add machine', 'Admin pairing', 'Rename group', 'Leave group'];
const MEMBER_PANEL_ACTIONS = ['Add machine', 'Redeem admin pairing code', 'Rename group', 'Leave group'];

async function isGated(page, locator) {
  return locator.evaluate((el) => {
    const button = el.closest('button') ?? el;
    const disabled = button.disabled === true || button.getAttribute('aria-disabled') === 'true';
    return disabled;
  });
}

async function runJoinedLeg(browser, html, { role, name }) {
  return runFixtureLeg(
    browser,
    html,
    name,
    { group: { mode: 'joined', role }, initStorage: { 'summrise.local.onboarded': '1' } },
    async ({ page, context, fixture, state, listeners, evidence }) => {
      const shot = async (file) => {
        const filePath = path.join(OUT, file);
        await page.screenshot({ path: filePath });
        evidence.screenshots.push(filePath);
      };

      state.phase = `${name}:boot`;
      await page.goto(`${fixture.base}/`, { waitUntil: 'domcontentloaded' });
      await waitForShell(page, { onboarding: 'false', groupState: 'joined' }, 30_000);
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      const chip = await chipText(page);
      assertEqual(chip, 'Group: home', `${name}: group chip`);
      const footer = normalize(await page.locator('[data-lf-rail-footer]').innerText());
      assert(/home/.test(footer), `${name}: rail footer missing group name: ${JSON.stringify(footer)}`);
      assert(footer.includes(`Group address: ${GROUP_ADDRESS}`), `${name}: rail footer missing the group address: ${JSON.stringify(footer)}`);
      assert(!/100\.\d+\.\d+\.\d+/.test(footer), `${name}: rail footer still shows an IP address: ${JSON.stringify(footer)}`);
      assert(new RegExp(role, 'i').test(footer), `${name}: rail footer missing role ${role}: ${JSON.stringify(footer)}`);
      assert(/2\s*member/i.test(footer) || /\b2\b/.test(footer), `${name}: rail footer missing member count: ${JSON.stringify(footer)}`);

      const tabs = await readTabs(page);
      assertEqual(tabs.fleet.map((entry) => entry.key).join(','), FLEET_ORDER.join(','), `${name}: Fleet nav entries`);
      assertEqual(tabs.fleet.map((entry) => entry.label).join(','), FLEET_ORDER.map((key) => FLEET_LABELS[key]).join(','), `${name}: Fleet nav labels`);
      assertEqual(tabs.railTabs.map((entry) => entry.key).join(','), TAB_ORDER.join(','), `${name}: Machine tabs remain`);
      await assertNoLoginWall(page, `${name} boot`);
      await assertNoReadingFleet(page);
      await assertNoBusy(page, `${name} boot`);
      await page.screenshot({ path: path.join(OUT, `${name}-terminal.png`) });
      evidence.screenshots.push(path.join(OUT, `${name}-terminal.png`));
      evidence.shell = { chip, footer, fleet: tabs.fleet, railTabs: tabs.railTabs.map((entry) => entry.key) };
      step(`${name}: joined shell — chip "${chip}", Fleet nav Overview/Machines/Activity/Access, footer shows group facts`);
      await assertSkipLink(page, `${name} shell`);
      await assertNarrowRailNames(page, `${name} shell`);

      // --- group panel: facts, both MCP endpoints, actions and role gating -----------------------
      state.phase = `${name}:group-panel`;
      await page.locator('[data-lf-group-chip]').click();
      const dialog = page.locator('[role="dialog"]:visible').first();
      await dialog.waitFor({ state: 'visible', timeout: wait(8_000) });
      const panel = dialog.locator('[data-lf-group-panel]');
      await panel.waitFor({ state: 'visible', timeout: wait(8_000) });
      const dialogInfo = await dialog.evaluate((el) => ({
        role: el.getAttribute('role'),
        ariaLabel: el.getAttribute('aria-label'),
        tag: el.tagName
      }));
      assertEqual(dialogInfo.role, 'dialog', `${name}: group panel role`);
      assertEqual(dialogInfo.ariaLabel, 'Group "home"', `${name}: group panel aria-label`);
      const panelText = normalize(await panel.innerText());
      const field = async (selector) => {
        const locator = panel.locator(selector);
        assert((await locator.count()) >= 1, `${name}: group panel missing ${selector}`);
        return normalize(await locator.first().innerText());
      };
      const groupId = await field('[data-lf-group-id]');
      const groupAddress = await field('[data-lf-group-address]');
      const addressLabel = await panel.evaluate((el) => {
        const row = [...el.querySelectorAll('dl.lf-facts > div')].find((entry) => entry.querySelector('[data-lf-group-address]') !== null);
        return row?.querySelector('dt')?.textContent?.replace(/\s+/g, ' ').trim() ?? null;
      });
      const groupRole = await field('[data-lf-group-role]');
      const groupMembers = await field('[data-lf-group-members]');
      const mcpLocal = await field('[data-lf-mcp-local]');
      const mcpGroup = await field('[data-lf-mcp-group]');
      const memberList = panel.locator('[data-lf-member-list]');
      assert((await memberList.count()) >= 1, `${name}: group panel has no [data-lf-member-list]`);
      const memberListText = normalize(await memberList.first().innerText());
      assert(groupId.includes(GROUP_ID), `${name}: group panel id field: ${JSON.stringify(groupId)}`);
      assert(groupAddress.includes(GROUP_ADDRESS), `${name}: group panel address field: ${JSON.stringify(groupAddress)}`);
      assertEqual(addressLabel, 'Group address', `${name}: group panel address row label`);
      assert(!/Host private address|private address/i.test(panelText), `${name}: group panel still asks for a private address`);
      assert(new RegExp(role, 'i').test(groupRole), `${name}: group panel role field: ${JSON.stringify(groupRole)}`);
      assert(/2 machines/i.test(groupMembers) && /1 online/i.test(groupMembers) && /1 offline/i.test(groupMembers), `${name}: group panel member summary: ${JSON.stringify(groupMembers)}`);
      assert(memberListText.includes(HOSTNAME), `${name}: group panel member list missing this machine: ${JSON.stringify(memberListText)}`);
      assert(memberListText.includes(OTHER_NAME), `${name}: group panel member list missing peer: ${JSON.stringify(memberListText)}`);
      assert(/Online/i.test(memberListText) && /Offline/i.test(memberListText), `${name}: group panel member list missing presence: ${JSON.stringify(memberListText)}`);
      assert(/this machine/i.test(memberListText), `${name}: group panel member list does not mark this machine: ${JSON.stringify(memberListText)}`);
      assert(mcpLocal.includes('/mcp'), `${name}: group panel local MCP endpoint: ${JSON.stringify(mcpLocal)}`);
      assert(mcpGroup.includes('/mcp/all'), `${name}: group panel group MCP endpoint: ${JSON.stringify(mcpGroup)}`);
      assert(!/console\.saisi\.online/i.test(panelText), `${name}: group panel names console.saisi.online`);

      const actions = {};
      for (const action of role === 'admin' ? ADMIN_PANEL_ACTIONS : MEMBER_PANEL_ACTIONS) {
        const button = panel.getByRole('button', { name: action, exact: true });
        const count = await button.count();
        assert(count >= 1, `${name}: group panel missing action "${action}"`);
        actions[action] = { count, gated: await isGated(page, button.first()), enabled: await button.first().isEnabled() };
      }
      if (role === 'admin') {
        for (const action of ADMIN_PANEL_ACTIONS) {
          assert(actions[action].enabled, `${name}: admin action "${action}" is disabled for the admin`);
        }
      } else {
        for (const action of ['Add machine', 'Rename group']) {
          assert(actions[action].gated || !actions[action].enabled, `${name}: member can press admin action "${action}"`);
        }
        // The member's pairing entry is the redeem form, reachable and enabled; code generation
        // ("Admin pairing") is not offered at all to a member.
        assert(actions['Redeem admin pairing code'].enabled, `${name}: member cannot open the admin pairing redemption entry`);
        assertEqual(
          await panel.getByRole('button', { name: 'Admin pairing', exact: true }).count(),
          0,
          `${name}: member sees the admin code-generation entry`
        );
        assert(actions['Leave group'].enabled, `${name}: member cannot press Leave group`);
        const gatedNote = /admin\s*(only|can|required)|only\s+(an\s+)?admin|requires?\s+(an\s+)?admin|ask an admin/i.test(panelText);
        assert(gatedNote, `${name}: member group panel has no admin-gating note: ${JSON.stringify(panelText.slice(0, 400))}`);
      }
      await page.screenshot({ path: path.join(OUT, `${name}-group-panel.png`) });
      evidence.screenshots.push(path.join(OUT, `${name}-group-panel.png`));
      evidence.groupPanel = {
        ariaLabel: dialogInfo.ariaLabel,
        groupId,
        groupAddress,
        addressLabel,
        groupRole,
        members: groupMembers.slice(0, 200),
        memberList: memberListText.slice(0, 300),
        mcpLocal,
        mcpGroup,
        actions,
        gatedNote: role === 'member' ? /admin/i.test(panelText) : null
      };
      if (role === 'admin') {
        // The admin's Add machine flow: the panel asks the group host for a one-time join code and
        // shows the group address the new machine joins with.
        await panel.getByRole('button', { name: 'Add machine', exact: true }).click();
        const createCode = panel.getByRole('button', { name: 'Create join code', exact: true });
        await createCode.waitFor({ state: 'visible', timeout: wait(8_000) });
        await createCode.click();
        const enrollBlock = panel.locator('[data-lf-enroll-code]');
        await enrollBlock.waitFor({ state: 'visible', timeout: wait(8_000) });
        const enrollText = normalize(await enrollBlock.innerText());
        assert(enrollText.includes(JOIN_CODE), `${name}: Add machine code block: ${JSON.stringify(enrollText)}`);
        assert(enrollText.includes(GROUP_ADDRESS), `${name}: Add machine code block lost the group address: ${JSON.stringify(enrollText)}`);
        assert(/Group address/i.test(enrollText), `${name}: Add machine code block does not label the group address: ${JSON.stringify(enrollText)}`);
        assert(state.group.actionCalls.includes('enroll'), `${name}: Add machine never posted /api/group/enroll`);
        evidence.groupPanel.enroll = { address: GROUP_ADDRESS, code: JOIN_CODE };
        // Back to the panel's main page, then the admin pairing flow: the host answers with the
        // pairing code and the group address the member needs.
        await panel.locator('button.lf-back').click();
        await panel.getByRole('button', { name: 'Admin pairing', exact: true }).waitFor({ state: 'visible', timeout: wait(8_000) });
        await panel.getByRole('button', { name: 'Admin pairing', exact: true }).click();
        const issueButton = panel.getByRole('button', { name: 'Issue pairing code', exact: true });
        await issueButton.waitFor({ state: 'visible', timeout: wait(8_000) });
        await issueButton.click();
        const pairBlock = panel.locator('[data-lf-pair-code]');
        await pairBlock.waitFor({ state: 'visible', timeout: wait(8_000) });
        const pairText = normalize(await pairBlock.innerText());
        const pairHost = normalize(await panel.locator('[data-lf-pair-host]').first().innerText());
        const pairCode = normalize(await panel.locator('[data-lf-pair-code-value]').first().innerText());
        assert(pairText.includes(PAIR_CODE), `${name}: admin pairing code block: ${JSON.stringify(pairText)}`);
        assert(pairText.includes(GROUP_ADDRESS), `${name}: admin pairing code block lost the group address: ${JSON.stringify(pairText)}`);
        assert(/Group address/i.test(pairText), `${name}: admin pairing code block does not label the group address: ${JSON.stringify(pairText)}`);
        assertEqual(pairHost, GROUP_ADDRESS, `${name}: admin pairing group address field`);
        assertEqual(pairCode, PAIR_CODE, `${name}: admin pairing code field`);
        assert(state.group.actionCalls.includes('pair'), `${name}: Admin pairing never posted /api/group/pair`);
        evidence.groupPanel.pairing = { address: pairHost, code: pairCode };
      }
      await closeDialog(page, `${name} group panel`);
      step(`${name}: group panel — id/group address/role/members, both MCP endpoints, actions${role === 'member' ? ' gated for member' : ' and admin pairing'}`);

      // --- Fleet pages, hydrated from /api/group/* only ------------------------------------------
      state.phase = `${name}:fleet-overview`;
      await clickFleet(page, 'overview');
      await assertFleetActive(page, 'overview');
      await waitForCondition(async () => (await bodyText(page)).includes(OTHER_NAME), { timeoutMs: wait(12_000), interval: 150, label: `${name}: Overview machine list` });
      const overviewText = await bodyText(page);
      assert(overviewText.includes(GROUP_NAME), `${name}: Overview does not show the group name`);
      await shot(`${name}-overview.png`);
      const overviewCalls = { fleet: state.group.fleetCalls, audit: state.group.auditCalls };
      step(`${name}: Fleet Overview lists group machines from /api/group/fleet`);

      state.phase = `${name}:fleet-machines`;
      await clickFleet(page, 'machines');
      await assertFleetActive(page, 'machines');
      await waitForCondition(async () => (await bodyText(page)).includes(OTHER_NAME), { timeoutMs: wait(12_000), interval: 150, label: `${name}: Machines list` });
      await shot(`${name}-machines.png`);
      step(`${name}: Fleet Machines lists members`);

      state.phase = `${name}:fleet-activity`;
      await clickFleet(page, 'activity');
      await assertFleetActive(page, 'activity');
      await waitForCondition(async () => {
        const text = await bodyText(page);
        return text.includes('terminal.create') || text.includes('Opened a terminal on this machine');
      }, { timeoutMs: wait(12_000), interval: 150, label: `${name}: Activity audit window` });
      await shot(`${name}-activity.png`);
      assert(state.group.auditCalls >= 1, `${name}: Fleet Activity never read /api/group/audit`);
      // Today's rows keep the short clock; the previous-day row names its day so 16:30 cannot read
      // as today's 16:30 (fixture README observation 3).
      const activityTimes = await page.evaluate(() =>
        [...document.querySelectorAll('[data-lf-fleet-page="activity"] tbody tr')].map((row) => ({
          time: row.querySelector('time')?.textContent?.trim() ?? null,
          text: (row.textContent ?? '').replace(/\s+/g, ' ').trim()
        }))
      );
      const oldRow = activityTimes.find((row) => /Listed files on the previous day/.test(row.text));
      assert(oldRow, `${name}: Activity lost the previous-day audit line (${JSON.stringify(activityTimes)})`);
      assert(/^Yesterday \d{2}:\d{2}$/.test(oldRow.time ?? ''), `${name}: previous-day Activity time has no day marker: ${JSON.stringify(oldRow)}`);
      const todayRows = activityTimes.filter((row) => row !== oldRow);
      assert(todayRows.length >= 1, `${name}: Activity lost today's audit rows`);
      assert(
        todayRows.every((row) => /^\d{2}:\d{2}$/.test(row.time ?? '')),
        `${name}: today's Activity time carries a day marker: ${JSON.stringify(todayRows)}`
      );
      evidence.activityTimes = activityTimes.map((row) => row.time);
      step(`${name}: Fleet Activity draws the group audit window from /api/group/audit`);

      state.phase = `${name}:fleet-access`;
      await clickFleet(page, 'access');
      await assertFleetActive(page, 'access');
      await waitForCondition(async () => (await bodyText(page)).includes(TOKEN_NAME), {
        timeoutMs: wait(12_000),
        interval: 150,
        label: `${name}: Access token list`
      });
      const accessText = await bodyText(page);
      assert(state.group.tokenCalls >= 1, `${name}: Fleet Access never read /api/group/tokens`);
      assert(/\/mcp/.test(accessText), `${name}: Access page does not name the local /mcp endpoint`);
      assert(/\/mcp\/all/.test(accessText), `${name}: Access page does not name the group /mcp/all endpoint`);
      assert(accessText.includes(TOKEN_NAME), `${name}: Access page does not show the mocked fleet token ${TOKEN_NAME}`);
      assert(!/console\.saisi\.online/i.test(accessText), `${name}: Access page names console.saisi.online`);
      // "Epoch & custody" prints the readable moment, never the raw `updated_at_ms` integer.
      const epochRows = await page.evaluate(() =>
        [...document.querySelectorAll('section[aria-labelledby="lf-access-epoch"] dl.lf-facts > div')].map((row) => ({
          label: row.querySelector('dt')?.textContent?.trim() ?? null,
          value: row.querySelector('dd')?.textContent?.trim() ?? null
        }))
      );
      const updatedRow = epochRows.find((row) => row.label === 'Updated');
      assert(updatedRow, `${name}: Access Epoch & custody has no Updated fact (${JSON.stringify(epochRows)})`);
      assert(
        /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} \(/.test(updatedRow.value ?? ''),
        `${name}: Access Updated is not a readable time: ${JSON.stringify(updatedRow)}`
      );
      assert(!/^\d{10,}$/.test(updatedRow.value ?? ''), `${name}: Access Updated prints raw milliseconds: ${JSON.stringify(updatedRow)}`);
      evidence.accessEpoch = { updated: updatedRow.value };
      await shot(`${name}-access.png`);
      if (role === 'member') {
        assert(/Only a group admin can mint or revoke AI tokens/i.test(accessText), `${name}: member Access page has no admin-gating note`);
        assertEqual(await page.getByRole('button', { name: 'Mint token', exact: true }).count(), 0, `${name}: member sees the Mint token form`);
        const revoke = page.getByRole('button', { name: 'Revoke', exact: true });
        assert((await revoke.count()) >= 1, `${name}: member cannot see the read-only token row`);
        assertEqual(await revoke.first().isEnabled(), false, `${name}: member can press Revoke`);
      } else {
        await page.getByLabel('Token name').fill('gate-mint');
        await page.getByRole('button', { name: 'Mint token', exact: true }).click();
        await waitForCondition(async () => (await bodyText(page)).includes('lf-fixture-token-shown-once'), {
          timeoutMs: wait(10_000),
          interval: 150,
          label: `${name}: minted token shown once`
        });
        assert(state.group.actionCalls.includes('tokens.create'), `${name}: Mint token never posted /api/group/tokens`);
        evidence.tokenMint = { name: 'gate-mint', shownOnce: true };
      }
      evidence.fleet = {
        pages: [...FLEET_ORDER],
        overviewCalls,
        auditCalls: state.group.auditCalls,
        tokenCalls: state.group.tokenCalls,
        epochCalls: state.group.epochCalls,
        accessHasLocalMcp: /\/mcp/.test(accessText),
        accessHasGroupMcp: /\/mcp\/all/.test(accessText),
        accessShowsToken: accessText.includes(TOKEN_NAME)
      };
      step(`${name}: Fleet Access — mocked token ${TOKEN_NAME}, /mcp and /mcp/all, no console origin`);

      if (role === 'member') {
        // --- member admin pairing: reachable redeem entry, host refusal, role refresh --------------
        state.phase = `${name}:pairing`;
        await page.locator('[data-lf-group-chip]').click();
        const pairDialog = page.locator('[role="dialog"]:visible').first();
        await pairDialog.waitFor({ state: 'visible', timeout: wait(8_000) });
        const pairPanel = pairDialog.locator('[data-lf-group-panel]');
        await pairPanel.waitFor({ state: 'visible', timeout: wait(8_000) });
        await pairPanel.getByRole('button', { name: 'Redeem admin pairing code', exact: true }).click();
        await pairPanel
          .getByRole('heading', { name: 'Redeem admin pairing code', exact: true })
          .waitFor({ state: 'visible', timeout: wait(8_000) });
        assertEqual(
          await pairPanel.getByRole('button', { name: 'Issue pairing code', exact: true }).count(),
          0,
          `${name}: member pairing view offers admin code generation`
        );
        assert(
          /Only a group admin can issue a pairing code/i.test(normalize(await pairPanel.innerText())),
          `${name}: member pairing view has no admin-only note for code generation`
        );
        await page.screenshot({ path: path.join(OUT, `${name}-pairing-redeem.png`) });
        evidence.screenshots.push(path.join(OUT, `${name}-pairing-redeem.png`));
        const pairingInput = pairPanel.getByRole('textbox', { name: 'Pairing code', exact: true });
        const redeemButton = pairPanel.getByRole('button', { name: 'Redeem pairing code', exact: true });
        // A wrong code is refused by the host with its own sentence; nothing changes.
        await pairingInput.fill(MEMBER_PAIRING_WRONG);
        await redeemButton.click();
        await waitForCondition(async () => /invalid or has expired/i.test(normalize(await pairPanel.innerText())), {
          timeoutMs: wait(10_000),
          interval: 150,
          label: `${name}: pairing code refusal`
        });
        assertEqual(state.group.pairRedeemBodies.length, 1, `${name}: wrong pairing code did not post /api/group/pair/redeem`);
        assertEqual(state.group.pairRedeemBodies[0].code, MEMBER_PAIRING_WRONG, `${name}: wrong pairing code body`);
        assert(!state.group.actionCalls.includes('pair'), `${name}: member posted /api/group/pair`);
        assertEqual(state.group.role, 'member', `${name}: a refused pairing code changed the role`);
        // The admin's code makes this machine admin; the status refresh updates the cached role and
        // the panel's admin-only actions unlock.
        await pairingInput.fill(PAIR_CODE);
        await redeemButton.click();
        await waitForCondition(async () => /now a group admin/i.test(normalize(await pairPanel.innerText())), {
          timeoutMs: wait(10_000),
          interval: 150,
          label: `${name}: pairing redemption confirmation`
        });
        assertEqual(state.group.pairRedeemBodies.length, 2, `${name}: valid pairing code did not post /api/group/pair/redeem`);
        assertEqual(state.group.pairRedeemBodies[1].code, PAIR_CODE, `${name}: valid pairing code body`);
        await waitForCondition(async () => {
          const cached = await page.evaluate(() => {
            try {
              return JSON.parse(localStorage.getItem('summrise.local.group') ?? 'null')?.role ?? null;
            } catch {
              return null;
            }
          });
          return cached === 'admin';
        }, { timeoutMs: wait(8_000), interval: 150, label: `${name}: cached group role after pairing redemption` });
        const cachedRole = await page.evaluate(() => {
          try {
            return JSON.parse(localStorage.getItem('summrise.local.group') ?? 'null')?.role ?? null;
          } catch {
            return null;
          }
        });
        assertEqual(cachedRole, 'admin', `${name}: cached group role after pairing redemption`);
        // Back on the panel's main page: the role is Admin and the admin-only actions are enabled.
        await pairPanel.locator('button.lf-back').click();
        await waitForCondition(async () => /Admin/.test(normalize(await pairPanel.locator('[data-lf-group-role]').first().innerText())), {
          timeoutMs: wait(8_000),
          interval: 150,
          label: `${name}: panel role after pairing`
        });
        for (const action of ['Add machine', 'Admin pairing', 'Rename group']) {
          assert(
            await pairPanel.getByRole('button', { name: action, exact: true }).isEnabled(),
            `${name}: admin action "${action}" stayed gated after pairing`
          );
        }
        assert(state.group.statusCalls >= 2, `${name}: pairing redemption did not refresh /api/group/status`);
        evidence.memberPairing = {
          actions: state.group.actionCalls.filter((entry) => entry.startsWith('pair')),
          wrongCodePosted: state.group.pairRedeemBodies[0].code,
          redeemedCode: state.group.pairRedeemBodies[1].code,
          cachedRole,
          roleAfter: state.group.role
        };
        await closeDialog(page, `${name} pairing panel`);
        step(`${name}: member pairing — redeem entry reachable, wrong code refused, valid code refreshed the role to admin`);
      }

      // --- back to the local machine workspace, still joined -------------------------------------
      state.phase = `${name}:back-to-machine`;
      await clickRailTab(page, 'terminal');
      await assertTabActive(page, 'terminal', { title: HOSTNAME });
      await page.getByRole('button', { name: 'New session', exact: true }).waitFor({ state: 'visible', timeout: wait(15_000) });
      step(`${name}: local Machine tabs remain one click away while joined`);

      // --- final assertions ----------------------------------------------------------------------
      state.phase = `${name}:assertions`;
      assertForbiddenRequests(state.requests, HUB_LEGACY_FORBIDDEN, name);
      await assertNoLoginWall(page, `${name} final`);
      await assertNoReadingFleet(page);
      await assertNoOperatorCookie(page, context, listeners, state, name);
      await assertNoExternalRequests(page, listeners, state, fixture.base, name);
      // The member leg deliberately submits one wrong pairing code: the host's 400 refusal is
      // expected there and nowhere else.
      assertPageClean({
        listeners,
        state,
        label: name,
        allowedRefusals:
          role === 'member'
            ? [...EXPECTED_BOOT_REFUSALS, { path: '/api/group/pair/redeem', status: 400 }]
            : EXPECTED_BOOT_REFUSALS
      });
      evidence.group = {
        role,
        roleAfter: state.group.role,
        statusCalls: state.group.statusCalls,
        fleetCalls: state.group.fleetCalls,
        auditCalls: state.group.auditCalls,
        tokenCalls: state.group.tokenCalls,
        epochCalls: state.group.epochCalls,
        actionCalls: state.group.actionCalls,
        legacyFleetCalls: 0,
        chip,
        footer
      };
      evidence.network = {
        requests: [...new Set(state.requests.map((request) => `${request.method} ${request.path}${request.search}`))].sort(),
        refusals: state.refusals.map(normalizeRefusal),
        externalRequests: [],
        consoleOriginRequests: []
      };
    }
  );
}

// ---------- optional real-device leg ---------------------------------------------------------

async function freePort() {
  const server = http.createServer();
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const port = server.address().port;
  await new Promise((resolve) => server.close(resolve));
  return port;
}

function runChild(bin, args, logPath) {
  const fd = openSync(logPath, 'a');
  const child = spawn(bin, args, { cwd: REPO, env: { ...process.env }, stdio: ['ignore', fd, fd] });
  child.once('exit', () => {
    try {
      closeSync(fd);
    } catch {
      /* already closed */
    }
  });
  return child;
}

async function stopChild(child, graceMs = 5000) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  try {
    child.kill('SIGTERM');
  } catch {
    /* gone */
  }
  await Promise.race([new Promise((resolve) => child.once('exit', resolve)), sleep(graceMs)]);
  if (child.exitCode === null && child.signalCode === null) {
    try {
      child.kill('SIGKILL');
    } catch {
      /* gone */
    }
    await Promise.race([new Promise((resolve) => child.once('exit', resolve)), sleep(1000)]);
  }
}

async function httpGetJson(url, timeoutMs = 3000) {
  const response = await fetch(url, { signal: AbortSignal.timeout(timeoutMs) });
  const text = await response.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    json = null;
  }
  return { status: response.status, text, json, headers: Object.fromEntries(response.headers.entries()) };
}

async function waitForRealHealth(base, child, timeoutMs = 25_000) {
  const deadline = Date.now() + timeoutMs;
  let last = null;
  while (Date.now() < deadline) {
    if (child.exitCode !== null) throw new Error(`the real device exited with code ${child.exitCode} before /health answered`);
    try {
      const answer = await httpGetJson(`${base}/health`, 1500);
      if (answer.status === 200) return answer;
      last = answer.status;
    } catch (error) {
      last = error.message;
    }
    await sleep(250);
  }
  throw new Error(`the real local-role device never answered /health (${last})`);
}

async function runRealLeg(browser, html) {
  const bin = options.deviceBin;
  if (!bin || !existsSync(bin)) throw new Error(`real leg: binary not found at ${bin}`);
  const root = path.join(OUT, 'real-device');
  if (existsSync(root)) rmSync(root, { recursive: true, force: true });
  const dirs = { root, data: path.join(root, 'data'), install: path.join(root, 'install'), logs: path.join(root, 'logs') };
  for (const dir of [dirs.data, dirs.install, dirs.logs]) mkdirSync(dir, { recursive: true });
  const port = await freePort();
  const base = `http://127.0.0.1:${port}`;
  const logPath = path.join(dirs.logs, 'device.log');
  const child = runChild(bin, ['--install', dirs.install, '--data', dirs.data, '--port', String(port), '--release-version', RELEASE_VERSION], logPath);
  const listeners = createListeners();
  const evidence = { leg: 'real', base, binary: bin, log: logPath, markers: {}, screenshots: [] };
  let context = null;
  let page = null;
  // The real leg drives a real device, not the fixture: `unknownRoutes` stays empty, and the
  // phase starts at setup so a failure before onboarding still reports where it happened.
  const state = { phase: 'real:setup', unknownRoutes: [] };
  try {
    const health = await waitForRealHealth(base, child);
    assertEqual(health.json?.status, 'ok', 'real /health status');
    assertEqual(health.json?.scope, 'local', 'real /health scope');
    const session = await httpGetJson(`${base}/session`);
    assertEqual(session.status, 200, 'real /session status');
    assertEqual(session.json?.scope, 'local', 'real /session scope');
    assertEqual(session.json?.via, 'local', 'real /session via');
    assert(typeof session.json?.name === 'string' && session.json.name.trim() !== '', 'real /session carries the machine name');
    assertEqual(session.json?.version, RELEASE_VERSION, 'real /session version');
    assert(!(session.headers['set-cookie'] ?? '').includes('='), 'real /session set a cookie');
    const rootPage = await fetch(`${base}/`).then(async (response) => ({ status: response.status, text: await response.text() }));
    assertEqual(rootPage.status, 200, 'real GET / status');
    assert(/id="root"/.test(rootPage.text), 'real GET / is not the embedded page');
    evidence.health = { status: health.json.status, scope: health.json.scope, version: health.json.version };
    evidence.session = { scope: session.json.scope, via: session.json.via, name: session.json.name, version: session.json.version, deviceId: session.json.device_id ?? null };

    context = await browser.newContext({
      viewport: { width: 1200, height: 800 },
      locale: 'en-US',
      colorScheme: 'light',
      forcedColors: 'none',
      reducedMotion: 'no-preference'
    });
    await installProbes(context, {});
    page = await context.newPage();
    page.setDefaultTimeout(wait(30_000));
    page.setDefaultNavigationTimeout(wait(30_000));
    attachListeners(page, listeners);

    state.phase = 'real:onboarding';
    await page.goto(`${base}/`, { waitUntil: 'domcontentloaded' });
    await waitForShell(page, { onboarding: 'true' }, 30_000);
    await page.locator('[data-lf-onboarding]').waitFor({ state: 'visible', timeout: wait(15_000) });
    await assertNoLoginWall(page, 'real onboarding');
    await assertNoReadingFleet(page);
    await assertSkipLink(page, 'real onboarding');
    await page.screenshot({ path: path.join(OUT, 'real-onboarding.png') });
    evidence.screenshots.push(path.join(OUT, 'real-onboarding.png'));
    step(`real: onboarding on ${base} (${session.json.name} / ${session.json.version})`);

    state.phase = 'real:enter';
    await page.locator('[data-lf-onboarding]').getByRole('button', { name: 'Use this machine only', exact: true }).click();
    await waitForShell(page, { onboarding: 'false', groupState: 'local' }, 25_000);
    await assertTabActive(page, 'terminal');
    const tabs = await readTabs(page);
    assertEqual(tabs.railTabs.map((entry) => entry.key).join(','), TAB_ORDER.join(','), 'real: rail Machine tabs');
    assertEqual(tabs.stripTabs.map((entry) => entry.key).join(','), TAB_ORDER.join(','), 'real: tab strip');
    const chip = await chipText(page);
    assertEqual(chip, 'Local only', 'real: local-only group chip');
    await assertNoFleetNav(page, 'real local shell');
    await assertSkipLink(page, 'real local shell');
    await assertNarrowRailNames(page, 'real local shell');

    state.phase = 'real:terminal';
    await page.getByRole('button', { name: 'New session', exact: true }).waitFor({ state: 'visible', timeout: wait(15_000) });
    await page.getByRole('button', { name: 'New session', exact: true }).click();
    await page.locator('.term-host .xterm, [data-lf-tab-body="terminal"] .xterm').first().waitFor({ state: 'visible', timeout: wait(20_000) });
    await page.locator('.term-host .xterm, [data-lf-tab-body="terminal"] .xterm').first().click();
    await page.keyboard.type(MARKER, { delay: 20 });
    await waitForXtermMarker(page, MARKER, 25_000);
    const localMcpRequests = listeners.requests.filter((request) => request.path === '/api/local/mcp');
    assert(localMcpRequests.length >= 1, 'real: the Terminal never posted /api/local/mcp');
    for (const request of localMcpRequests) {
      let body = null;
      try {
        body = JSON.parse(request.postData ?? 'null');
      } catch {
        body = null;
      }
      assert(
        body && body.jsonrpc === '2.0' && typeof body.method === 'string' && !('request' in body) && !('device_id' in body),
        `real: a /api/local/mcp post was not raw JSON-RPC: ${String(request.postData ?? '').slice(0, 200)}`
      );
    }
    assert(
      localMcpRequests.some((request) => (request.postData ?? '').includes('terminal.create')) &&
        localMcpRequests.some((request) => (request.postData ?? '').includes('terminal.write')),
      'real: terminal.create/write did not both travel over /api/local/mcp'
    );
    await page.screenshot({ path: path.join(OUT, 'real-terminal.png') });
    evidence.screenshots.push(path.join(OUT, 'real-terminal.png'));
    evidence.terminal = { marker: MARKER, localMcpPosts: localMcpRequests.length, xterm: true };
    step(`real: real pty marker ${MARKER} read back through POST /api/local/mcp`);

    state.phase = 'real:assertions';
    assertForbiddenRequests(listeners.requests, HUB_LEGACY_FORBIDDEN, 'real');
    assertForbiddenRequests(listeners.requests, [{ name: '/api/group non-status', pattern: /^\/api\/group\/(?!status$)/ }], 'real');
    await assertNoLoginWall(page, 'real final');
    await assertNoReadingFleet(page);
    await assertNoOperatorCookie(page, context, listeners, { setCookies: [] }, 'real');
    await assertNoExternalRequests(page, listeners, state, base, 'real');
    const unexpected = listeners.responses.filter(
      (response) =>
        response.status >= 400 &&
        !EXPECTED_LOCAL_REFUSALS.some((allowed) => allowed.path === response.path && allowed.status === response.status)
    );
    assert(unexpected.length === 0, `real: unexpected HTTP refusal(s): ${unexpected.map((response) => `${response.status} ${response.path}`).join('; ')}`);
    assertEqual(listeners.pageErrors.length, 0, 'real: uncaught page errors');
    assert(state.phase === 'real:assertions', 'real leg did not reach its assertions');
    evidence.passed = true;
    return { passed: true, evidence };
  } catch (error) {
    const message = String(error?.message ?? error);
    const failure = { leg: 'real', phase: state.phase, message, at: new Date().toISOString() };
    try {
      if (page) {
        failure.url = page.url();
        failure.bodyText = (await bodyText(page)).slice(0, 3000);
        failure.screenshot = path.join(OUT, 'failure-real.png');
        await page.screenshot({ path: failure.screenshot });
      }
    } catch {
      /* page gone */
    }
    jsonWrite(path.join(OUT, 'failure-real.json'), {
      ...failure,
      requests: listeners.requests.map((request) => ({ method: request.method, path: request.path, status: listeners.responses.find((r) => r.path === request.path)?.status ?? null })),
      consoleErrors: listeners.consoleErrors,
      pageErrors: listeners.pageErrors,
      logTail: existsSync(logPath) ? readFileSync(logPath, 'utf8').slice(-2000) : ''
    });
    evidence.passed = false;
    evidence.failure = failure;
    return { passed: false, evidence, failure };
  } finally {
    if (context) await context.close().catch(() => {});
    await stopChild(child);
    if (!options.keep && existsSync(root)) rmSync(root, { recursive: true, force: true });
  }
}

// ---------- main -----------------------------------------------------------------------------

async function main() {
  if (options.help) {
    printHelp();
    return;
  }
  if (!existsSync(DIST_INDEX)) usageFail(`built page not found at ${DIST_INDEX}; run npm run build first`);
  const html = readFileSync(DIST_INDEX, 'utf8');
  const htmlSha = sha256Hex(html);
  mkdirSync(OUT, { recursive: true });
  const chromiumPath = findChromium();
  if (!existsSync(chromiumPath)) usageFail(`no Chromium found (set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH); looked at ${chromiumPath}`);
  const started = new Date().toISOString();
  const evidence = {
    gate: 'local',
    version: 1,
    startedAt: started,
    releaseVersion: RELEASE_VERSION,
    artifactRoot: OUT,
    dist: { path: DIST_INDEX, sha256: htmlSha, bytes: Buffer.byteLength(html) },
    chromium: chromiumPath,
    waitScale: WAIT_SCALE,
    markers: { local: MARKER, unreachable: MARKER_UNREACHABLE },
    legs: {},
    failures: []
  };
  console.log(`${SCRIPT}: start ${started} — page ${DIST_INDEX} (${htmlSha.slice(0, 12)}), chromium ${chromiumPath}, artifacts ${OUT}`);
  const browser = await chromium.launch({ executablePath: chromiumPath, headless: true, args: ['--no-sandbox'] });
  const failures = [];
  try {
    const wanted = (leg) => !options.only || options.only.includes(leg);
    if (wanted('local')) {
      const result = await runLocalLeg(browser, html);
      evidence.legs.local = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    if (wanted('join')) {
      const result = await runJoinLeg(browser, html);
      evidence.legs.join = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    if (wanted('unreachable')) {
      const result = await runUnreachableLeg(browser, html);
      evidence.legs.unreachable = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    if (wanted('host-down')) {
      const result = await runHostDownLeg(browser, html);
      evidence.legs['host-down'] = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    if (wanted('fleet-error')) {
      const result = await runFleetErrorLeg(browser, html);
      evidence.legs['fleet-error'] = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    if (wanted('joined')) {
      const result = await runJoinedLeg(browser, html, { role: 'admin', name: 'joined' });
      evidence.legs.joined = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    if (wanted('member')) {
      const result = await runJoinedLeg(browser, html, { role: 'member', name: 'member' });
      evidence.legs.member = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    if (wanted('group-remote')) {
      const result = await runGroupRemoteLeg(browser, html);
      evidence.legs['group-remote'] = result.evidence;
      if (!result.passed) failures.push(result.failure);
    }
    const realWanted = (wanted('real') || Boolean(options.deviceBin)) && !(options.only && !options.only.includes('real'));
    if (realWanted && options.deviceBin) {
      const result = await runRealLeg(browser, html);
      evidence.legs.real = result.evidence;
      if (!result.passed) failures.push(result.failure);
    } else if (options.only?.includes('real') && !options.deviceBin) {
      usageFail('--only real needs --device-bin <path> (or LOCAL_GATE_DEVICE_BIN)');
    } else {
      evidence.legs.real = { skipped: true, reason: 'no --device-bin / LOCAL_GATE_DEVICE_BIN; set it to run the real local-role device leg' };
    }
  } finally {
    await browser.close().catch(() => {});
  }
  const passed = failures.length === 0;
  evidence.passed = passed;
  evidence.failures = failures;
  evidence.endedAt = new Date().toISOString();
  evidence.durationMs = Date.parse(evidence.endedAt) - Date.parse(started);
  jsonWrite(path.join(OUT, 'evidence.json'), evidence);
  if (failures.length > 0) jsonWrite(path.join(OUT, 'failure.json'), failures);
  if (!passed) {
    for (const failure of failures) {
      console.log(`${SCRIPT}: failure ${failure.leg}:${failure.phase}: ${failure.message}`);
    }
    console.log(
      `${SCRIPT}: FAIL — ${failures.length} leg(s) failed: ${failures.map((failure) => `${failure.leg}:${failure.phase}`).join(', ')}; evidence ${path.join(OUT, 'evidence.json')}`
    );
    finish(1);
    return;
  }
  const fields = [];
  const local = evidence.legs.local;
  if (local?.passed) fields.push('onboarding=1', 'tabs=6', 'local=1', 'no_login=1', 'no_cookie=1', 'mcp=1', 'pty=1', 'marker=1', 'no_fleet=1', 'no_console_origin=1');
  const join = evidence.legs.join;
  if (join?.passed) fields.push('join=1', 'group_address=1');
  const unreachable = evidence.legs.unreachable;
  if (unreachable?.passed) fields.push('cached=1', 'unreachable_bound=1', 'retry=1');
  const hostDown = evidence.legs['host-down'];
  if (hostDown?.passed) fields.push('host_down=1', 'focus_refresh=1');
  const fleetError = evidence.legs['fleet-error'];
  if (fleetError?.passed) fields.push('fleet_error_bound=1', 'fleet_retry=1');
  const joined = evidence.legs.joined;
  if (joined?.passed) fields.push('joined=1', 'fleet=4', 'group_panel=1', 'admin_pairing=1', 'no_legacy_fleet=1');
  const member = evidence.legs.member;
  if (member?.passed) fields.push('member_gate=1', 'member_pairing=1');
  const groupRemote = evidence.legs['group-remote'];
  if (groupRemote?.passed) fields.push('group_remote=1', 'remote_mcp=1');
  if (evidence.legs.real?.passed) fields.push('real=1');
  console.log(`GATE:LOCAL OK ${fields.join(' ')}`);
  console.log(`${SCRIPT}: PASS — evidence ${path.join(OUT, 'evidence.json')} (${evidence.durationMs} ms)`);
  finish(0);
}

const options = parseArgs(process.argv.slice(2));
const watchdog = setTimeout(() => {
  console.error(`${SCRIPT}: watchdog — the run exceeded ${GLOBAL_TIMEOUT_MS} ms; failing before a hung browser or handle can stall CI`);
  process.exit(1);
}, GLOBAL_TIMEOUT_MS);
watchdog.unref();

/**
 * Finish with `code` without letting a leaked handle (a browser pipe, an SSE keep-alive) hold the
 * process open after the evidence is already on disk. The unref'd timer fires only if some other
 * handle is still alive; a clean run exits naturally and flushes stdout first.
 */
function finish(code) {
  clearTimeout(watchdog);
  process.exitCode = code;
  const force = setTimeout(() => process.exit(code), 2000);
  force.unref();
}

main().catch((error) => {
  console.error(`${SCRIPT}: fatal — ${error?.stack ?? error?.message ?? String(error)}`);
  finish(2);
});
