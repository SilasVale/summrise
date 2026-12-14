#!/usr/bin/env node
// =============================================================================================
// THE OVERFLOW PROBE.
//
// The page is one HTML file, but it still asks itself for JSON: this script starts the same
// loopback origin `screenshot.mjs` starts, answers the console's routes with the same fixture, and
// then walks the whole matrix instead of taking a photograph: every destination at every width, in
// TWO builds of the page, judged against the same checks, so a fix can be compared with the page it
// came from in one run.
//
//   OVERFLOW_BEFORE / OVERFLOW_AFTER  the two built single-file pages (default paths under /mnt/build)
//   OVERFLOW_JSON                    where the report lands
//   OVERFLOW_WIDTHS                  comma-separated widths to run (default: the full matrix)
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH / CONSOLE_BROWSER  the Chromium to launch
//
// The fixture and navigation helpers below are copied from `screenshot.mjs` (a probe is not a
// second gate; it measures the same page the screenshot script photographs), and the measurement
// is deliberately browser-side: every box, its computed overflow and its source-file guess.
// =============================================================================================

import * as playwright from 'playwright';
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { readdirSync, readFileSync } from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');

const BUILDS = [
  {
    id: 'before',
    commit: '718fe1a2',
    html: process.env.OVERFLOW_BEFORE || '/mnt/build/page-redesign/overflow-before/index.html'
  },
  {
    id: 'after',
    commit: '272696c9',
    html: process.env.OVERFLOW_AFTER || '/mnt/build/page-redesign/overflow-after/index.html'
  }
];
const WIDTHS = process.env.OVERFLOW_WIDTHS
  ? process.env.OVERFLOW_WIDTHS.split(',').map(Number).filter((n) => Number.isFinite(n) && n > 0)
  : [360, 390, 480, 481, 600, 640, 700, 767, 768, 800, 1280];
const OUT_JSON = process.env.OVERFLOW_JSON || '/mnt/build/page-redesign/overflow-probe.json';

// 5 global destinations + the 8 machine tabs = 13. `device` and `device-overview` land on the same
// tab (the machine destination opens its Overview); both are listed because the brief names both.
const DESTINATIONS = [
  { id: 'home', label: 'Overview', heading: 'Overview' },
  { id: 'machines', label: 'Machines', heading: 'Machines' },
  { id: 'activity', label: 'Activity', heading: 'Activity' },
  { id: 'access', label: 'Access', heading: 'Access' },
  { id: 'device', device: true, tab: 'Overview', label: 'Machine' },
  ...[
    ['overview', 'Overview'],
    ['terminal', 'Terminal'],
    ['screen', 'Screen'],
    ['files', 'Files'],
    ['runs', 'Runs'],
    ['tools', 'Tools'],
    ['memory', 'Memory'],
    ['machine', 'Machine']
  ].map(([tab, label]) => ({ id: `device-${tab}`, device: true, tab: label, label }))
];

const viewportFor = (width) => ({ width, height: width < 640 ? 844 : 900 });
const round1 = (n) => Math.round(n * 10) / 10;
const messageOf = (error) => (error instanceof Error ? error.message : String(error));

// ---------------------------------------------------------------------------------------------
// The fixture, the loopback origin and the navigation: copied from `scripts/screenshot.mjs`.
// ---------------------------------------------------------------------------------------------


const NOW = Date.now();
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const GIB = 1024 ** 3;
const TIB = 1024 ** 4;

/** A stable 64-hex id for a label: the console's ids and token record ids are that shape. */
function hexId(label) {
  return createHash('sha256').update(`summrise-console-screenshot:${label}`).digest('hex');
}

const DEVICE = {
  workshop: hexId('device/workshop'),
  attic: hexId('device/attic'),
  studio: hexId('device/studio'),
  legacy: hexId('device/legacy'),
  stale: hexId('device/stale')
};
const TOKEN = {
  workshop: hexId('token/workshop'),
  attic: hexId('token/attic'),
  fleet: hexId('token/fleet')
};

// Mirrors `src/useToolCatalogue.ts`, which mirrors the device's registry. These are the names a grant
// form offers; /tools is the console's served copy, with each tool's destructive flag.
const TOOL_NAMES = [
  'files.read',
  'files.write',
  'files.mkdir',
  'files.list',
  'memory.append',
  'memory.update',
  'memory.delete',
  'memory.search',
  'memory.list',
  'memory.export',
  'terminal.create',
  'terminal.write',
  'terminal.read',
  'terminal.resize',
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

// What a plugin exposes once it is running: two friendly tools, and the screenshot of a hub with
// something a built-in cannot do.
const PLUGIN_TOOL_NAMES = ['hello.greet', 'hello.echo'];
const DESTRUCTIVE_TOOLS = new Set([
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

/// The live catalogue for one device. `legacy` is an older build: its list has no `plugins.*`, which
/// is exactly how the page detects the "newer Summrise" state.
function liveToolsFor(deviceId) {
  const names =
    deviceId === DEVICE.legacy
      ? TOOL_NAMES.filter((name) => !name.startsWith('plugins.'))
      : TOOL_NAMES;
  const tools = names.map((name) => ({
    name,
    description: `${name} on this machine`,
    inputSchema: { type: 'object', properties: {}, additionalProperties: false },
    source: 'builtin',
    capability: name.split('.')[0],
    destructive: DESTRUCTIVE_TOOLS.has(name)
  }));
  if (deviceId === DEVICE.workshop) {
    for (const name of PLUGIN_TOOL_NAMES) {
      tools.push({
        name,
        description: `${name} from the Hello plugin`,
        inputSchema: {
          type: 'object',
          properties:
            name === 'hello.greet'
              ? { name: { type: 'string', description: 'Who to greet' } }
              : { text: { type: 'string', description: 'Text to echo' } },
          required: name === 'hello.echo' ? ['text'] : []
        },
        source: 'plugin:hello',
        capability: 'hello',
        destructive: false
      });
    }
  }
  return tools;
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

const DEVICES = [
  {
    id: DEVICE.workshop,
    name: 'workshop',
    online: true,
    version: '0.3.42',
    last_seen_ms: NOW - 12_000,
    last_frame_ms: NOW - 12_000,
    registered_at_ms: NOW - 41 * DAY,
    last_attempt: { attempts: 2, reason: 'connection reset by peer' },
    host: {
      os: { name: 'Windows 11 Pro', version: '10.0.26100', arch: 'x86_64' },
      machine: 'DESKTOP-WORKSHOP',
      uptime_s: 3 * 86_400 + 4 * 3_600 + 18 * 60,
      cpu: { cores: 16 },
      memory: { total_bytes: 64 * GIB, available_bytes: 27 * GIB + 412 * 1024 * 1024 },
      disks: [
        { name: 'C:', total_bytes: 1024 * GIB, free_bytes: 312 * GIB },
        { name: 'D:', total_bytes: 2 * TIB, free_bytes: Math.round(1.34 * TIB) }
      ],
      sessions: [
        { id: 1, user: null, state: 'connected' },
        { id: 2, user: 'operator', state: 'active' }
      ],
      helper: { registered: true, pid: 4812, session: 2 },
      update: {
        current: { version: '0.3.42', channel: 'stable' },
        previous: { version: '0.3.41', channel: 'stable' },
        pending: null,
        last_swap: { outcome: 'applied', version: '0.3.42', at_ms: NOW - 2 * DAY - 3 * HOUR },
        repairs: [
          {
            at_ms: NOW - 9 * DAY,
            from: 'baseline',
            sha256: hexId('repair/workshop')
          }
        ]
      }
    }
  },
  {
    id: DEVICE.attic,
    name: 'attic',
    online: true,
    version: '0.3.42',
    last_seen_ms: NOW - 38_000,
    last_frame_ms: NOW - 38_000,
    registered_at_ms: NOW - 12 * DAY,
    last_attempt: null,
    host: {
      os: { name: 'Ubuntu', version: '24.04.1 LTS', arch: 'x86_64' },
      machine: 'attic',
      uptime_s: 11 * 86_400 + 6 * 3_600,
      cpu: { cores: 8 },
      memory: { total_bytes: 16 * GIB, available_bytes: 9 * GIB + 700 * 1024 * 1024 },
      disks: [{ name: '/', total_bytes: 512 * GIB, free_bytes: 241 * GIB }],
      sessions: [],
      helper: { registered: false, pid: null, session: null },
      update: {
        current: { version: '0.3.42', channel: 'stable' },
        previous: null,
        pending: { version: '0.3.43', channel: 'canary' },
        last_swap: { outcome: 'applied', version: '0.3.42', at_ms: NOW - 6 * HOUR },
        repairs: []
      }
    }
  },
  {
    id: DEVICE.studio,
    name: 'studio',
    online: false,
    version: '0.3.30',
    last_seen_ms: NOW - 3 * HOUR - 21 * MINUTE,
    last_frame_ms: NOW - 3 * HOUR - 21 * MINUTE,
    registered_at_ms: NOW - 80 * DAY,
    last_attempt: { attempts: 5, reason: 'timed out waiting for the channel hello' },
    host: {
      os: { name: 'macOS', version: '15.1', arch: 'arm64' },
      machine: 'studio.local',
      uptime_s: 2 * 86_400 + 5 * 3_600,
      cpu: { cores: 10 },
      memory: { total_bytes: 32 * GIB, available_bytes: 6 * GIB },
      disks: [{ name: 'Macintosh HD', total_bytes: 1 * TIB, free_bytes: 194 * GIB }],
      sessions: [{ id: 1, user: 'operator', state: 'disconnected' }],
      helper: { registered: false, pid: null, session: null },
      update: {
        current: { version: '0.3.30', channel: 'stable' },
        previous: { version: '0.3.29', channel: 'stable' },
        pending: null,
        last_swap: {
          outcome: 'rolled_back',
          version: '0.3.30',
          at_ms: NOW - 18 * DAY,
          reason: 'the new build did not answer the probe'
        },
        repairs: []
      }
    }
  },
  {
    id: DEVICE.stale,
    name: 'stale',
    online: true,
    version: '0.3.42',
    last_seen_ms: NOW - 8_000,
    last_frame_ms: NOW - 8_000,
    registered_at_ms: NOW - 60 * DAY,
    host: {
      os: { name: 'Windows 11 Pro', version: '10.0.26100', arch: 'x86_64' },
      machine: 'DESKTOP-STALE',
      uptime_s: 2 * 86_400,
      cpu: { cores: 12 },
      memory: { total_bytes: 32 * GIB, available_bytes: 11 * GIB },
      disks: [{ name: 'C:', total_bytes: 512 * GIB, free_bytes: 120 * GIB }]
    }
  },
  {
    id: DEVICE.legacy,
    name: 'legacy',
    online: true,
    version: '0.3.18',
    last_seen_ms: NOW - 26_000,
    last_frame_ms: NOW - 26_000,
    registered_at_ms: NOW - 120 * DAY,
    host: {
      os: { name: 'Windows 11 Pro', version: '10.0.22631', arch: 'x86_64' },
      machine: 'DESKTOP-LEGACY',
      uptime_s: 9 * 86_400,
      cpu: { cores: 8 },
      memory: { total_bytes: 32 * GIB, available_bytes: 18 * GIB },
      disks: [{ name: 'C:', total_bytes: 512 * GIB, free_bytes: 90 * GIB }]
    }
  }
];

const TOKENS = [
  {
    id: TOKEN.workshop,
    name: 'workshop-dsh',
    device_id: DEVICE.workshop,
    tools: [
      'files.list',
      'files.read',
      'terminal.create',
      'terminal.write',
      'terminal.read',
      'terminal.screen',
      'browser.list',
      'browser.screenshot',
      'system.process_list',
      'state.get'
    ],
    allow_destructive: false,
    created_at_ms: NOW - 12 * DAY,
    last_used_ms: NOW - 4 * MINUTE,
    expires_at_ms: null
  },
  {
    id: TOKEN.attic,
    name: 'attic-ops',
    device_id: DEVICE.attic,
    tools: ['runs.exec', 'runs.list', 'system.process_list', 'system.net_test', 'host.facts'],
    allow_destructive: true,
    created_at_ms: NOW - 5 * DAY,
    last_used_ms: null,
    expires_at_ms: NOW + 26 * DAY
  },
  {
    id: TOKEN.fleet,
    name: 'dsh-fleet',
    device_id: '',
    device_ids: [DEVICE.workshop, DEVICE.attic, DEVICE.studio],
    tools: [
      'files.list',
      'files.read',
      'memory.search',
      'memory.list',
      'monitor.list',
      'monitor.status',
      'runs.list',
      'system.process_list',
      'host.facts'
    ],
    allow_destructive: false,
    created_at_ms: NOW - 2 * DAY,
    last_used_ms: NOW - 26 * MINUTE,
    expires_at_ms: null
  }
];

/** The console writes a sentence for every stored line; the stub must too, or the page renders codes. */
const LINE_SENTENCES = {
  'runs.exec': 'Ran a command',
  'terminal.write': 'Typed into a terminal',
  'terminal.list': 'Listed the terminal sessions',
  'files.read': 'Read a file',
  'files.list': 'Listed a folder',
  'memory.search': 'Searched its memory',
  'state.get': "Read the machine's state",
  'browser.screenshot': 'Read the browser\'s page',
  'system.net_test': 'Tested a connection',
  'tools/list': "Listed the machine's tools"
};
const KIND_SENTENCES = {
  grant: 'Issued a grant',
  token: 'Issued a client token',
  token_revoke: 'Revoked a client token',
  register: 'A machine registered',
  enroll: 'Created an enrollment code',
  denied: 'Refused a request'
};

/** One audit line, newest first in the list below. `kind` is the console's closed set. */
function auditLine(
  agoMs,
  kind,
  { device, status = 200, tool = null, detail = null, token = null, caller = null } = {}
) {
  const line = { ts_ms: NOW - agoMs, kind, status };
  if (device) line.device_id = device;
  if (tool) line.tool = tool;
  if (detail) line.detail = detail;
  if (token) line.token_id = token;
  // WHO MADE THE CALL. The fixture's proxied rows are a client's; the console's own terminal reads
  // say so explicitly, and the timeline marks them with its quiet word.
  if (kind === 'mcp' || caller) line.caller = caller ?? 'client';
  line.sentence =
    (tool && LINE_SENTENCES[tool]) ?? KIND_SENTENCES[kind] ?? (tool ? `Used \`${tool}\`` : 'Listed the tools');
  return line;
}

const AUDIT = [
  auditLine(50_000, 'mcp', {
    device: DEVICE.workshop,
    tool: 'runs.exec',
    detail: 'run r-1 exited 0 in 42 ms',
    token: TOKEN.workshop
  }),
  auditLine(2 * MINUTE, 'mcp', { device: DEVICE.workshop, tool: 'terminal.write' }),
  // The console's own read: the terminal page's ten-second `terminal.list`. It is in the record and
  // in the timeline, marked "console", and the Now band does not count it as the AI's work.
  auditLine(4 * MINUTE, 'mcp', { device: DEVICE.workshop, tool: 'terminal.list', caller: 'console' }),
  auditLine(5 * MINUTE, 'mcp', { device: DEVICE.attic, tool: 'files.list', token: TOKEN.fleet }),
  auditLine(8 * MINUTE, 'mcp', { device: DEVICE.attic, tool: 'runs.exec', token: TOKEN.attic }),
  auditLine(13 * MINUTE, 'mcp', {
    device: DEVICE.workshop,
    tool: 'memory.search',
    detail: 'jsonrpc error -32002',
    token: TOKEN.fleet
  }),
  auditLine(21 * MINUTE, 'mcp', { device: DEVICE.studio, tool: 'state.get' }),
  auditLine(34 * MINUTE, 'grant', { device: DEVICE.workshop, detail: 'allow_destructive=true' }),
  auditLine(47 * MINUTE, 'token', { device: DEVICE.attic, detail: 'allow_destructive=true' }),
  auditLine(1 * HOUR + 4 * MINUTE, 'mcp', {
    device: DEVICE.workshop,
    tool: 'browser.screenshot',
    token: TOKEN.workshop
  }),
  auditLine(1 * HOUR + 18 * MINUTE, 'mcp', {
    device: DEVICE.attic,
    tool: 'system.net_test',
    token: TOKEN.attic
  }),
  auditLine(1 * HOUR + 42 * MINUTE, 'denied', {
    device: DEVICE.studio,
    status: 403,
    detail: 'grant_expired'
  }),
  auditLine(2 * HOUR + 3 * MINUTE, 'register', { device: DEVICE.attic }),
  auditLine(3 * HOUR + 12 * MINUTE, 'mcp', {
    device: DEVICE.workshop,
    tool: 'runs.exec',
    detail: 'jsonrpc error -32001',
    token: TOKEN.workshop
  }),
  auditLine(4 * HOUR + 8 * MINUTE, 'token_revoke', { device: DEVICE.studio, detail: 'revoked' }),
  auditLine(5 * HOUR + 31 * MINUTE, 'enroll'),
  auditLine(6 * HOUR + 2 * MINUTE, 'denied', {
    device: DEVICE.workshop,
    status: 403,
    detail: 'grant_expired'
  }),
  auditLine(7 * HOUR + 19 * MINUTE, 'grant', { device: DEVICE.attic, detail: 'allow_destructive=false' }),
  auditLine(9 * HOUR + 44 * MINUTE, 'register', { device: DEVICE.workshop }),
  auditLine(12 * HOUR + 6 * MINUTE, 'mcp', {
    device: DEVICE.attic,
    tool: 'monitor.probe',
    token: TOKEN.fleet
  }),
  auditLine(18 * HOUR + 25 * MINUTE, 'token', { device: DEVICE.workshop, detail: 'allow_destructive=false' })
];

/**
 * P2-12's long day: 1000 audit lines across one calendar day, newest first. The page asks the
 * console for its cap, so this is what a busy machine's "Today" is. Each sentence carries the row
 * number, which lets the harness wait for the LAST row by name and not only by count.
 */
const BIG_AUDIT = (() => {
  const dayStart = new Date(NOW);
  dayStart.setHours(0, 0, 0, 0);
  // Spread the day's lines from a second ago back towards midnight. The step is at least 1 ms so no
  // two rows can share the audit's (time, tool, status) identity.
  const step = Math.max(1, Math.floor((NOW - dayStart.getTime() - MINUTE) / 999));
  const tools = ['files.read', 'files.list', 'runs.exec', 'terminal.write', 'memory.search', 'system.net_test'];
  return Array.from({ length: 1000 }, (_, index) => {
    const tool = tools[index % tools.length];
    const line = auditLine(1_000 + index * step, 'mcp', {
      device: index % 3 === 0 ? DEVICE.attic : DEVICE.workshop,
      tool,
      ...(index % 53 === 0 ? { detail: 'jsonrpc error -32002' } : {})
    });
    line.sentence = `Call ${index + 1} · ${line.sentence}`;
    return line;
  });
})();

/** The audit the stub serves. The activity-1000 scenario swaps the long day in and puts it back. */
let stubAudit = AUDIT;

function denialLine(agoMs, detail, status) {
  return { ts_ms: NOW - agoMs, kind: 'denied', status, detail };
}

const DENIALS = [
  denialLine(35_000, 'bad_operator_token', 401),
  denialLine(2 * MINUTE, 'missing_session', 401),
  denialLine(6 * MINUTE, 'unknown_device', 404),
  denialLine(14 * MINUTE, 'bad_device_token', 401),
  denialLine(28 * MINUTE, 'expired_session', 401),
  denialLine(46 * MINUTE, 'suppressed 17', 429),
  denialLine(1 * HOUR + 7 * MINUTE, 'bad_registration_proof', 401)
];

const CONNECTIONS = {
  [DEVICE.workshop]: [
    { id: 'conn-workshop-shell', name: 'Workshop PowerShell', kind: 'pty' },
    {
      id: 'conn-workshop-ssh',
      name: 'Workshop SSH',
      kind: 'ssh',
      host: 'workshop.lan',
      port: 22,
      user: 'operator'
    }
  ],
  [DEVICE.attic]: [
    {
      id: 'conn-attic-serial',
      name: 'Attic console',
      kind: 'serial',
      port_path: '/dev/ttyUSB0',
      baud: 115200
    }
  ],
  [DEVICE.studio]: []
};

const SESSION = { authenticated: true, email: 'operator@summrise.test', via: 'token' };
const HEALTH = { version: '0.3.218', devices: DEVICES.length };
const MESH = { configured: true, broker: 'https://mesh.summrise.test' };

const ICON_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
  'base64'
);


async function startServer() {
  const server = http.createServer((request, response) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1');
    if (request.method === 'GET' && (url.pathname === '/' || url.pathname === '/index.html')) {
      response.writeHead(200, {
        'content-type': 'text/html; charset=utf-8',
        'cache-control': 'no-store'
      });
      response.end(currentHtml);
      return;
    }
    if (
      request.method === 'GET' &&
      (url.pathname === '/assets/icon.png' || url.pathname === '/favicon.ico')
    ) {
      response.writeHead(200, { 'content-type': 'image/png', 'cache-control': 'no-store' });
      response.end(ICON_PNG);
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
  if (!address || typeof address === 'string') {
    throw new Error('the loopback server did not report a port');
  }
  return { server, origin: `http://127.0.0.1:${address.port}` };
}

async function stopServer(server) {
  if (!server) return;
  await new Promise((resolve) => {
    server.close(() => resolve());
    if (typeof server.closeAllConnections === 'function') server.closeAllConnections();
  });
}

// ---------------------------------------------------------------------------------------------

const INSTALLER = { available: false };

const WORKSPACE = { id: 'screenshot-workspace-01', name: 'Screenshot workspace', policy: 'open', principals: 2, granted: [] };

const API_PATHS = new Set([
  '/session',
  '/auth',
  '/logout',
  '/fleet',
  '/audit',
  '/denials',
  '/health',
  '/tokens',
  '/tools',
  '/mesh',
  '/enroll',
  '/grants',
  '/workspace',
  '/installer',
  '/journal/read',
  '/journal/day',
  '/mcp',
  '/mcp/all'
]);

function isApiPath(pathname) {
  return (
    API_PATHS.has(pathname) ||
    pathname === '/events' ||
    pathname.startsWith('/fleet/') ||
    pathname.startsWith('/tokens/')
  );
}

function json(body, status = 200) {
  return { status, body };
}

function noContent() {
  return { status: 204, body: null };
}

function requestBody(request) {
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
  if (method === 'GET' && pathname === '/workspace') return json(WORKSPACE);
  // A fixture device has no retained journal: the honest answer is `journal: false` with no rows,
  // not a 404 the page has to guess about (the shape journal.read / journal.day return).
  if (method === 'GET' && pathname === '/journal/read') {
    return json({ device: url.searchParams.get('device') ?? '', journal: false, oldest_seq: 0, last_seq: 0, rows: [], more: false, read_at_ms: NOW, unknown: false });
  }
  if (method === 'GET' && pathname === '/journal/day') {
    return json({ device: url.searchParams.get('device') ?? '', journal: false, day_start_ms: Number(url.searchParams.get('from')), day_end_ms: Number(url.searchParams.get('to')), oldest_seq: 0, last_seq: 0, scanned: 0, more: false,
      calls: Object.fromEntries(['console', 'panel', 'mesh', 'loopback', 'unknown'].map((key) => [key, { calls: 0, failed: 0 }])), read_at_ms: NOW, unknown: false });
  }
  // No installer staged is a normal console answer, not a missing route.
  if (method === 'GET' && pathname === '/installer') return json(INSTALLER);
  // **THE SHELL READS THESE AT BOOT.** They are companion facts (the day's counts and the file the
  // window reads); without an answer the whole audit read rejects and every page wears the failure
  // banner, which covers the machine menu the gallery clicks. Home draws neither, so the fixture's
  // values are the empty day and an unnamed source, not invented rows.
  if (method === 'GET' && pathname === '/audit/day') {
    return json({
      client_calls: 0,
      failed: 0,
      console: 0,
      console_failed: 0,
      poll: 0,
      poll_failed: 0,
      unattributed: 0,
      unattributed_failed: 0
    });
  }
  if (method === 'GET' && pathname === '/audit/source') {
    return json({ file: 'audit.jsonl', size_bytes: 0, newest_ts_ms: NOW, oldest_ts_ms: NOW });
  }
  if (method === 'GET' && pathname === '/audit') {
    // `/audit` honours `limit` the way the console does: missing is 20, above 1000 is clamped. The
    // activity-1000 scenario can therefore show its 1000 rows only because the page asked for 1000;
    // a window that slid back to 200 would fail the wait, not quietly photograph a slice.
    const raw = Number(url.searchParams.get('limit') ?? 20);
    const limit = Number.isFinite(raw) ? Math.max(0, Math.min(Math.trunc(raw), 1000)) : 20;
    // `?device=` is applied during the read, like the console's own scan: a selected machine's
    // window is its lines, not a slice of the fleet's that another machine may have filled.
    const device = url.searchParams.get('device');
    const window = device === null ? stubAudit : stubAudit.filter((line) => line.device_id === device);
    return json(window.slice(0, limit));
  }
  // The page follows the audit as it happens; the stub answers with one snapshot, in the order the
  // console sends it (oldest first), so the Now band and the timeline are photographed live rather
  // than stuck on "Reconnecting".
  if (method === 'GET' && pathname === '/events') {
    const lines = stubAudit.slice(0, 8).reverse();
    return { status: 200, sse: `event: snapshot\ndata: ${JSON.stringify({ lines })}\n\n` };
  }
  if (method === 'GET' && pathname === '/denials') return json(DENIALS);
  if (method === 'GET' && pathname === '/tools') return json(TOOL_NAMES.map((name) => ({ name })));
  if (method === 'GET' && pathname === '/mesh') return json(MESH);
  if (method === 'POST' && pathname === '/auth') {
    return json({ token: 'srm_screenshot_stub', expires_at_ms: NOW + HOUR });
  }
  if (method === 'POST' && pathname === '/logout') return noContent();
  if (method === 'POST' && pathname === '/enroll') {
    return json({ code: '7F3K-9Q2M', expires_at_ms: NOW + 10 * MINUTE });
  }
  if (method === 'POST' && pathname === '/mcp') {
    const body = requestBody(request);
    const name = body?.request?.params?.name;
    // THE OFFLINE FIXTURE ANSWERS LIKE AN OFFLINE DEVICE. `studio` is the machine the fleet marks
    // down; a proxy call to it is the console's 503 (`device reconnecting`), not a successful empty
    // answer — otherwise the photographs would show a working page on a machine that is not there.
    if (body?.device_id === DEVICE.studio) {
      return json({ error: 'device reconnecting', retry_after_ms: 1000 }, 503);
    }
    // The workspace photographs need the two calls a pty open makes; the ANSWER is empty output, not
    // a fake shell. Every other tool is still a loud failure.
    if (name === 'terminal.list') return json({ result: { content: [{ type: 'text', text: '[]' }] } });
    if (name === 'system.process_list') {
      return json({ result: { content: [{ type: 'text', text: '[]' }] } });
    }
    // The browser view is photographed without a runtime: the empty sentence and the install/retry
    // affordances are the state an operator hits on a clean machine.
    if (name === 'browser.list') {
      return json({ result: { content: [{ type: 'text', text: '[]' }] } });
    }
    if (name === 'hello.echo') {
      const text = String(body?.request?.params?.arguments?.text ?? '');
      if (text === 'error') {
        return json({
          result: {
            isError: true,
            content: [{ type: 'text', text: 'the plugin refused: that text is not allowed' }]
          }
        });
      }
      return json({
        result: { content: [{ type: 'text', text: JSON.stringify({ echo: text }) }] }
      });
    }
    if (name === 'monitor.list') {
      // Watched services are Home's and the machine page's summary; none are configured here, the
      // truthful empty state of a fixture console (monitorApi.readMonitors' contract).
      return json({
        result: {
          content: [
            { type: 'text', text: JSON.stringify({ ok: true, interval_secs: 15, targets: [] }) }
          ]
        }
      });
    }
    if (name === 'plugins.list') {
      const deviceId = body?.device_id;
      const plugins = deviceId === DEVICE.workshop ? PLUGINS : [];
      return json({ result: { content: [{ type: 'text', text: JSON.stringify(plugins) }] } });
    }
    if (name === 'plugins.inspect') {
      const path = String(body?.request?.params?.arguments?.path ?? '');
      if (path.toLowerCase().includes('hello')) {
        return json({
          result: {
            content: [
              {
                type: 'text',
                text: JSON.stringify({
                  id: 'com.example.hello',
                  namespace: 'hello',
                  name: 'Hello',
                  version: '0.1.0',
                  description: 'Two friendly tools, and the reference for writing a plugin.'
                })
              }
            ]
          }
        });
      }
      return json({
        result: {
          isError: true,
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                code: 'NO_MANIFEST',
                message: 'No plugin.json in that folder.',
                action: 'Open the guide'
              })
            }
          ]
        }
      });
    }
    if (name === 'state.get') {
      // The machine's own health and last events; the fixture is a healthy machine with one recorded call.
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ health: { status: 'ok', version: HEALTH.version, pid: 4242, poisoned: false }, state: {},
        events: [{ id: 1, event: 'fixture.state.read', tool: 'state.get', decision: 'allow', ok: true, transport: 'console', ts_ms: NOW }] }) }] } });
    }
    if (name === 'forward.list') {
      // The Machine tab reads the forward rules; none are configured in this fixture.
      return json({ result: { content: [{ type: 'text', text: '[]' }] } });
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
                  started_at_ms: NOW - 5 * 60_000,
                  stdout_bytes: 6,
                  stderr_bytes: 0
                }
              ])
            }
          ]
        }
      });
    }
    if (name === 'runs.exec') {
      // A run result the page renders into `.runs-stream pre`: one unbroken token wider than a phone
      // and one long spaced line, in both streams, so wrapping (not luck) is what keeps it inside.
      const long = 'x'.repeat(180);
      const wide = Array.from({ length: 40 }, (_, i) => `word${i}`).join(' ');
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                id: 'r-overflow-1',
                command: 'uname',
                args: ['-a'],
                cwd: '.',
                exit_code: 0,
                timed_out: false,
                duration_ms: 42,
                started_at_ms: NOW - 1_000,
                stdout: `Linux probe ${long}\n${wide}\n`,
                stderr: `warning: ${long}\n`,
                stdout_bytes: 260,
                stderr_bytes: 200,
                truncated: false,
                history_recorded: true
              })
            }
          ]
        }
      });
    }
    if (name === 'runs.get') {
      console.error('runs.get called', JSON.stringify(requestBody(request)));
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                id: 'r-1',
                command: 'echo',
                args: ['hello'],
                cwd: '.',
                exit_code: 0,
                timed_out: false,
                duration_ms: 42,
                started_at_ms: NOW - 5 * 60_000,
                stdout_bytes: 6,
                stderr_bytes: 0
              })
            }
          ]
        }
      });
    }
    if (name === 'terminal.create') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ id: 'shot-pty-1' }) }] } });
    }
    if (name === 'terminal.resize') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ rows: 24, cols: 80 }) }] } });
    }
    if (name === 'terminal.read') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ data: '', cursor: 0 }) }] } });
    }
    if (name === 'terminal.close') {
      return json({ result: { content: [{ type: 'text', text: '{}' }] } });
    }
    return null;
  }
  if (method === 'POST' && pathname === '/grants') {
    const body = requestBody(request);
    return json({
      grant: {
        device_id: body.device_id,
        tools: body.tools ?? [],
        expires_in_s: body.expires_in_s,
        allow_destructive: body.allow_destructive
      },
      signature: 'screenshot-stub-signature'
    });
  }

  if (method === 'GET' && pathname === '/fleet') return json(DEVICES);

  const liveTools = /^\/fleet\/([^/]+)\/tools$/.exec(pathname);
  if (liveTools && method === 'GET') {
    const id = decodeURIComponent(liveTools[1]);
    if (id === DEVICE.stale) {
      return json({ error: 'tools_unavailable', message: "the console could not read this machine's tools" }, 500);
    }
    return json({ tools: liveToolsFor(id) });
  }

  const fleet = /^\/fleet\/([^/]+)(?:\/(name|connections|mesh))?$/.exec(pathname);
  if (fleet) {
    const deviceId = decodeURIComponent(fleet[1]);
    const leaf = fleet[2];
    if (method === 'DELETE' && !leaf) return noContent();
    if (method === 'POST' && leaf === 'name') {
      const body = requestBody(request);
      return json({ id: deviceId, name: body.name ?? null });
    }
    if (leaf === 'connections' && method === 'GET') {
      return json(CONNECTIONS[deviceId] ?? []);
    }
    if (leaf === 'connections' && method === 'POST') {
      return json({ id: 'conn-screenshot-stub', ...requestBody(request) }, 201);
    }
    if (method === 'GET' && leaf === 'mesh') {
      return json({
        configured: true,
        reachable: deviceId !== DEVICE.studio,
        candidates: deviceId === DEVICE.studio ? 0 : 2
      });
    }
    return null;
  }

  const connection = /^\/fleet\/([^/]+)\/connections\/([^/]+)$/.exec(pathname);
  if (connection && method === 'DELETE') return noContent();

  if (pathname === '/tokens' && method === 'GET') return json(TOKENS);
  if (pathname === '/tokens' && method === 'POST') {
    const body = requestBody(request);
    // The probe mints a FLEET token because the Connect sheet draws its <pre class="config"> only
    // for one, and the real console writes the scope the form sent onto the record (`kind` and the
    // ids). screenshot.mjs's stub always spread TOKENS[0] (a device token), which would make the
    // config block unreachable; this copy answers what the console answers.
    const fleet = Array.isArray(body.device_ids);
    return json(
      {
        ...TOKENS[0],
        id: TOKEN.fleet,
        name: body.name ?? 'screenshot-stub',
        kind: fleet ? 'fleet' : 'device',
        device_id: fleet ? '' : body.device_id ?? TOKENS[0].device_id,
        ...(fleet ? { device_ids: body.device_ids } : {}),
        token: `srm_${'0'.repeat(64)}`
      },
      201
    );
  }
  if (/^\/tokens\/[^/]+\/rotate$/.test(pathname) && method === 'POST') {
    return json({ ...TOKENS[0], id: TOKEN.fleet, token: `srm_${'0'.repeat(64)}` }, 201);
  }
  if (/^\/tokens\/[^/]+$/.test(pathname) && method === 'DELETE') return noContent();

  return null;
}

function pathAndSearch(url) {
  return url.pathname + url.search;
}

async function fulfill(route, reply) {
  const headers = { 'cache-control': 'no-store' };
  if (reply.status === 204) {
    await route.fulfill({ status: 204, headers });
    return;
  }
  if (reply.sse !== undefined) {
    await route.fulfill({
      status: reply.status,
      headers: { ...headers, 'content-type': 'text/event-stream' },
      body: reply.sse
    });
    return;
  }
  await route.fulfill({
    status: reply.status,
    headers: { ...headers, 'content-type': 'application/json; charset=utf-8' },
    body: JSON.stringify(reply.body)
  });
}

// ---------------------------------------------------------------------------------------------
// Browser-side helpers.
// ---------------------------------------------------------------------------------------------


const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function newState(pass) {
  return {
    pass: pass.key,
    label: 'boot',
    pending: new Set(),
    pageErrors: [],
    apiFailures: [],
    consoleErrors: []
  };
}

async function installPage(page, state, origin) {
  page.on('pageerror', (error) => {
    state.pageErrors.push({ page: state.label, message: error.stack || error.message });
  });
  page.on('console', (message) => {
    if (message.type() === 'error') {
      state.consoleErrors.push({ page: state.label, message: message.text() });
    }
  });
  page.on('request', (request) => {
    try {
      if (isApiPath(new URL(request.url()).pathname)) state.pending.add(request);
    } catch {
      /* not an HTTP request */
    }
  });
  const done = (request) => state.pending.delete(request);
  page.on('requestfinished', done);
  page.on('requestfailed', (request) => {
    done(request);
    try {
      if (isApiPath(new URL(request.url()).pathname)) {
        state.apiFailures.push({
          page: state.label,
          method: request.method(),
          url: pathAndSearch(new URL(request.url())),
          status: null,
          detail: request.failure()?.errorText ?? 'request failed'
        });
      }
    } catch {
      /* a request we cannot name is not an API failure we can report */
    }
  });

  await page.route('**/*', async (route) => {
    const request = route.request();
    let url;
    try {
      url = new URL(request.url());
    } catch {
      await route.abort('blockedbyclient').catch(() => {});
      return;
    }

    // The page is served by the loopback server; its icon is too. Everything else is the console's
    // JSON surface and must be answered here.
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

    try {
      if (url.pathname === '/mcp') {
        const body = requestBody(request);
        const name = body?.request?.params?.name;
        const text = body?.request?.params?.arguments?.text;
        if (name === 'hello.echo' && text === 'slow') await delay(1200);
      }
      const reply = replyFor(request, url);
      if (reply) {
        await fulfill(route, reply);
        return;
      }
      if (isApiPath(url.pathname)) {
        // `/mcp` carries many tools behind one path: name the tool, or the failure does not say
        // which answer the fixture is missing.
        let tool = '';
        if (url.pathname === '/mcp') {
          try {
            tool = requestBody(request)?.request?.params?.name ?? '';
          } catch {
            /* not a JSON body */
          }
        }
        state.apiFailures.push({
          page: state.label,
          method: request.method(),
          url: pathAndSearch(url),
          status: 404,
          detail: `no stub for this API route${tool ? ` (${tool})` : ''}`
        });
        await fulfill(route, json({ error: 'screenshot_stub_missing', path: url.pathname }, 404));
        return;
      }
      await route.continue();
    } catch (error) {
      state.apiFailures.push({
        page: state.label,
        method: request.method(),
        url: pathAndSearch(url),
        status: null,
        detail: `route handler failed: ${error instanceof Error ? error.message : String(error)}`
      });
      await route
        .fulfill({
          status: 500,
          headers: { 'content-type': 'application/json; charset=utf-8' },
          body: JSON.stringify({ error: 'screenshot_route_failed' })
        })
        .catch(() => {});
    }
  });
}

async function settle(page, state, quietMs = 150) {
  const deadline = Date.now() + 5_000;
  while (state.pending.size > 0 && Date.now() < deadline) {
    await delay(25);
  }
  await delay(quietMs);
}

const isDevicePage = (meta) => meta.tab !== undefined;

async function assertPage(page, meta) {
  // THE PAGE NAME IS DRAWN ONCE, IN THE CONTENT. The top bar used to repeat it as a crumb; removing
  // that duplicate means this gate now checks the navigation's `aria-current` and the page's own
  // heading (below) instead of two copies of the same string agreeing.
  if (isDevicePage(meta)) {
    // On a machine workspace the rail deliberately carries no `aria-current`: the machine tab is
    // the page's one marker (Rail.tsx). Assert that marker and the machine page's own h1, which is
    // the chosen machine's name.
    try {
      await page
        .locator('nav.device-tabs')
        .getByRole('button', { name: meta.tab, exact: true })
        .and(page.locator('[aria-current="page"]'))
        .waitFor({ state: 'visible', timeout: 5_000 });
    } catch {
      throw new Error(`the machine workspace did not land on the ${meta.tab} tab`);
    }
    await page
      .locator('main .device-page h1.page-title')
      .first()
      .waitFor({ state: 'visible', timeout: 5_000 })
      .catch(() => {
        throw new Error('the machine workspace rendered without its machine heading');
      });
    return;
  }

  try {
    await page.waitForFunction(
      ({ label }) => {
        const active = document.querySelector('nav.rail .rail-btn[aria-current="page"]');
        return active !== null && active.getAttribute('title') === label;
      },
      { label: meta.label },
      { timeout: 5_000 }
    );
  } catch {
    const active = await page
      .locator('nav.rail .rail-btn[aria-current="page"]')
      .getAttribute('title')
      .catch(() => null);
    throw new Error(
      `navigation did not land on ${meta.label} (aria-current=${active ?? 'none'})`
    );
  }

  try {
    await page
      .locator('main')
      .getByRole('heading', { name: meta.heading, exact: true, level: 1 })
      .first()
      .waitFor({ state: 'visible', timeout: 5_000 });
  } catch {
    throw new Error(`the ${meta.label} page rendered without its "${meta.heading}" heading`);
  }
}

async function goTo(page, meta) {
  const phone = (page.viewportSize()?.width ?? 1280) < 640;
  if (isDevicePage(meta)) {
    // The machine destination lives in the rail's context group; its title becomes the selected
    // machine's name, so the group is the stable handle. At phone widths the rail is the drawer.
    if (phone) {
      await page.getByRole('button', { name: 'Navigation', exact: true }).click();
      await page.locator('.workspace-sidebar:not([hidden]) nav.rail').waitFor({ state: 'visible', timeout: 5_000 });
    }
    const button = page.locator('nav.rail .rail-context button');
    await button.waitFor({ state: 'visible', timeout: 5_000 });
    await button.click();
  } else if (phone) {
    // The bottom tab bar is the primary navigation below 640 px; the rail is the drawer's overflow.
    await page
      .locator('nav.mobile-tabbar')
      .getByRole('button', { name: meta.label, exact: true })
      .click();
  } else {
    // `title` carries the destination label: Rail.tsx sets `title={PAGE_LABELS[entry]}`.
    const button = page.locator(`nav.rail button[title=${JSON.stringify(meta.label)}]`);
    await button.waitFor({ state: 'visible', timeout: 5_000 });
    await button.click();
  }
  if (meta.tab) {
    const tab = page.locator('nav.device-tabs').getByRole('button', { name: meta.tab, exact: true });
    await tab.waitFor({ state: 'visible', timeout: 5_000 });
    await tab.click();
  }
  if (meta.view) {
    const view = page.getByRole('button', { name: meta.view, exact: true });
    await view.waitFor({ state: 'visible', timeout: 5_000 });
    await view.click();
  }
  await assertPage(page, meta);
}

async function boot(page, state, origin) {
  const response = await page.goto(origin + '/', {
    waitUntil: 'domcontentloaded',
    timeout: 30_000
  });
  if (!response || !response.ok()) {
    throw new Error(`GET / answered ${response ? response.status() : 'nothing'}`);
  }
  if (await page.locator('input#token').isVisible().catch(() => false)) {
    throw new Error('the page showed the sign-in form; /session was not accepted as authenticated');
  }
  // Below 640 px the rail is the drawer's content and is hidden until Navigation opens it; the
  // bottom tab bar is the primary navigation there. Above it the rail is the navigation.
  const phone = (page.viewportSize()?.width ?? 1280) < 640;
  if (phone) await page.locator('nav.mobile-tabbar').waitFor({ state: 'visible', timeout: 10_000 });
  else await page.locator('nav.rail').waitFor({ state: 'visible', timeout: 10_000 });
  try {
    // The fleet is the default; wait for its one h1 and for the fleet read to land. Home's default
    // view is the dashboard (one work card per machine); the fleet table is the Machines page.
    await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({
      state: 'visible',
      timeout: 10_000
    });
    await page.waitForFunction(
      () => document.querySelectorAll('.machine-work-card').length > 0 || document.querySelector('.empty-state'),
      null,
      { timeout: 10_000 }
    );
  } catch {
    const text = await page.locator('main').innerText().catch(() => '(no main)');
    throw new Error(`the fleet did not load on Home: ${JSON.stringify(text.replace(/\s+/g, ' ').slice(0, 300))}`);
  }
  await settle(page, state);
}

async function chooseMachine(page, state, name) {
  await page.locator('.machine-menu > summary').click();
  const menu = page.locator('.machine-pop');
  await menu.getByRole('button', { name: new RegExp(`^${name}`) }).click();
  await settle(page, state, 350);
}

// ---------------------------------------------------------------------------------------------
// The measurement, the judging and the report.
// ---------------------------------------------------------------------------------------------

// Selector -> source file inference. The built page is one minified HTML file, so a failing box is
// named by the class it carries and that class is looked up in the source tree this script ships
// beside. The line numbers are the current tree's; the before build's app.css is 3 commits older.
const sourceIndex = (() => {
  const index = new Map();
  const root = path.join(WEB, 'src');
  const files = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (/\.(css|tsx|ts)$/.test(entry.name)) files.push(full);
    }
  };
  try {
    walk(root);
  } catch {
    return index;
  }
  for (const file of files) {
    const lines = readFileSync(file, 'utf8').split('\n');
    lines.forEach((line, i) => {
      for (const match of line.matchAll(/\.([A-Za-z_][\w-]*)/g)) {
        if (!index.has(match[1])) index.set(match[1], `${path.relative(WEB, file)}:${i + 1}`);
      }
    });
  }
  return index;
})();

function inferSource(selector) {
  for (const match of String(selector).matchAll(/\.([A-Za-z_][\w-]*)/g)) {
    if (sourceIndex.has(match[1])) return sourceIndex.get(match[1]);
  }
  return null;
}

// ---------------------------------------------------------------------------------------------
// The measurement, run inside the page.
// ---------------------------------------------------------------------------------------------
async function measureState(page) {
  return page.evaluate(() => {
    const vw = window.innerWidth;
    const round = (n) => Math.round(n * 10) / 10;
    const cssPath = (el) => {
      const parts = [];
      let node = el;
      while (node && node.nodeType === 1 && parts.length < 6) {
        if (node.id) {
          parts.unshift('#' + node.id);
          break;
        }
        let part = node.tagName.toLowerCase();
        const cls = typeof node.className === 'string' ? node.className.trim().split(/\s+/).filter(Boolean) : [];
        if (cls.length) part += '.' + cls.slice(0, 2).join('.');
        const parent = node.parentElement;
        if (parent) {
          const same = [...parent.children].filter((child) => child.tagName === node.tagName);
          if (same.length > 1) part += `:nth-of-type(${same.indexOf(node) + 1})`;
        }
        parts.unshift(part);
        node = parent;
      }
      return parts.join(' > ');
    };
    const describe = (el) => {
      const rect = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      return {
        selector: cssPath(el),
        width: round(rect.width),
        left: round(rect.left),
        right: round(rect.right),
        scrollWidth: el.scrollWidth,
        clientWidth: el.clientWidth,
        overflowX: cs.overflowX,
        whiteSpace: cs.whiteSpace,
        text: (el.textContent || '').replace(/\s+/g, ' ').slice(0, 60)
      };
    };

    // Only a box the operator can actually see can overflow. Chromium still lays out the children
    // of a closed <details> popover, so without this a shut machine menu would be reported as a
    // scroller; `checkVisibility` asks the browser's own answer (display, visibility,
    // content-visibility, opacity) instead of guessing from a class name.
    const shown = (el) =>
      typeof el.checkVisibility === 'function'
        ? el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })
        : el.getClientRects().length > 0;
    const hscroll = [];
    const offscreen = [];
    for (const el of document.querySelectorAll('*')) {
      if (!(el instanceof Element) || !shown(el)) continue;
      const cs = getComputedStyle(el);
      const rect = el.getBoundingClientRect();
      if (rect.width > 0 && (rect.right > vw + 1 || rect.left < -1)) offscreen.push(describe(el));
      if (
        (cs.overflowX === 'auto' || cs.overflowX === 'scroll' || cs.overflowX === 'overlay') &&
        el.scrollWidth > el.clientWidth + 1
      ) {
        hscroll.push(describe(el));
      }
    }
    offscreen.sort((a, b) => b.right - a.right);

    const tabs = document.querySelector('nav.device-tabs');
    const deviceTabs = tabs
      ? {
          selector: cssPath(tabs),
          scrollWidth: tabs.scrollWidth,
          clientWidth: tabs.clientWidth,
          hScroll: Math.max(0, tabs.scrollWidth - tabs.clientWidth),
          overflowX: getComputedStyle(tabs).overflowX,
          flexWrap: getComputedStyle(tabs).flexWrap,
          right: round(tabs.getBoundingClientRect().right)
        }
      : null;

    const boxFacts = (el) => {
      const rect = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      return {
        selector: cssPath(el),
        left: round(rect.left),
        right: round(rect.right),
        width: round(rect.width),
        scrollWidth: el.scrollWidth,
        clientWidth: el.clientWidth,
        overflowX: cs.overflowX,
        whiteSpace: cs.whiteSpace
      };
    };

    const preConfig = [...document.querySelectorAll('pre.config')].slice(0, 5).map((pre) => {
      const parent = pre.parentElement;
      return {
        ...boxFacts(pre),
        parentSelector: parent ? cssPath(parent) : null,
        parentClientWidth: parent ? parent.clientWidth : null,
        parentRight: parent ? round(parent.getBoundingClientRect().right) : null
      };
    });

    const runsStreamPre = [...document.querySelectorAll('.runs-stream pre')].slice(0, 5).map((pre) => {
      const parent = pre.parentElement;
      const rect = pre.getBoundingClientRect();
      return {
        ...boxFacts(pre),
        right: round(rect.right),
        parentSelector: parent ? cssPath(parent) : null,
        parentClientWidth: parent ? parent.clientWidth : null,
        parentRight: parent ? round(parent.getBoundingClientRect().right) : null
      };
    });

    const tokenScroll = document.querySelector('.token-table-scroll');
    const tokenTable = document.querySelector('.token-table');
    const token = tokenScroll
      ? {
          selector: cssPath(tokenScroll),
          scrollWidth: tokenScroll.scrollWidth,
          clientWidth: tokenScroll.clientWidth,
          hScroll: Math.max(0, tokenScroll.scrollWidth - tokenScroll.clientWidth),
          overflowX: getComputedStyle(tokenScroll).overflowX,
          tableScrollWidth: tokenTable ? tokenTable.scrollWidth : null,
          tableRight: tokenTable ? round(tokenTable.getBoundingClientRect().right) : null
        }
      : null;

    const fleet = [...document.querySelectorAll('.fleet-table-wrap, .machine-work-card')].slice(0, 5).map((box) => {
      const rect = box.getBoundingClientRect();
      const cs = getComputedStyle(box);
      const clips = cs.overflowX === 'hidden' || cs.overflowX === 'clip';
      let clipped = 0;
      let maxRight = rect.right;
      let worst = null;
      if (clips) {
        for (const el of box.querySelectorAll('*')) {
          const r = el.getBoundingClientRect();
          if (r.width > 0 && r.right > rect.right + 1) {
            clipped += 1;
            if (r.right > maxRight) {
              maxRight = r.right;
              worst = describe(el);
            }
          }
        }
      }
      return {
        selector: cssPath(box),
        left: round(rect.left),
        right: round(rect.right),
        width: round(rect.width),
        overflowX: cs.overflowX,
        clipped,
        maxRight: round(maxRight),
        worst
      };
    });

    const bar = document.querySelector('nav.mobile-tabbar');
    const tabbar = bar
      ? { top: round(bar.getBoundingClientRect().top), height: round(bar.getBoundingClientRect().height) }
      : null;

    return {
      vw,
      vh: window.innerHeight,
      docScrollWidth: document.documentElement.scrollWidth,
      docOverflow: Math.max(0, document.documentElement.scrollWidth - vw),
      hscroll: hscroll.slice(0, 10),
      offscreen: offscreen.slice(0, 10),
      deviceTabs,
      preConfig,
      runsStreamPre,
      token,
      fleet,
      tabbar
    };
  });
}

// ---------------------------------------------------------------------------------------------
// Judging one state.
// ---------------------------------------------------------------------------------------------
const rows = new Map();
const states = [];
const failures = [];

function record(buildId, width, destination, check, status, detail) {
  const key = `${width}|${destination}|${check}`;
  let row = rows.get(key);
  if (!row) {
    row = { width, destination, check, before: null, after: null };
    rows.set(key, row);
  }
  row[buildId] = { status, detail: detail ?? null };
}

function judgeState(entry, metrics, width, meta) {
  const put = (check, status, detail) => {
    entry.checks[check] = { status, detail: detail ?? null };
    record(entry.build, width, meta.id, check, status, detail);
  };

  const widest = metrics.offscreen[0];
  put(
    'doc-no-hoverflow',
    metrics.docOverflow > 1 ? 'FAIL' : 'PASS',
    metrics.docOverflow > 1
      ? `document ${metrics.docScrollWidth}px > viewport ${metrics.vw}px by ${metrics.docOverflow}px` +
        (widest
          ? `; widest ${widest.selector} right=${widest.right} (${inferSource(widest.selector) ?? 'unknown file'})`
          : '')
      : `document ${metrics.docScrollWidth}px <= viewport+1 (${metrics.vw + 1}px)`
  );

  put(
    'no-hscroll-box',
    metrics.hscroll.length ? 'FAIL' : 'PASS',
    metrics.hscroll.length
      ? metrics.hscroll
          .slice(0, 5)
          .map(
            (h) =>
              `${h.selector} [${h.scrollWidth}>${h.clientWidth}, overflow-x:${h.overflowX}] ` +
              `(${inferSource(h.selector) ?? 'unknown file'})`
          )
          .join('; ')
      : 'no element has overflow-x auto/scroll with content wider than its box'
  );

  if (metrics.deviceTabs) {
    const t = metrics.deviceTabs;
    const detail =
      `nav.device-tabs ${t.scrollWidth}/${t.clientWidth} overflow-x:${t.overflowX} ` +
      `wrap:${t.flexWrap} (${inferSource(t.selector) ?? 'unknown file'})`;
    if (width >= 481 && width <= 767) put('device-tabs-no-hscroll', t.hScroll > 1 ? 'FAIL' : 'PASS', detail);
    else put('device-tabs-no-hscroll', 'SKIP', `outside the 481-767 band: ${detail}`);
  }

  if (metrics.preConfig.length) {
    const bad = metrics.preConfig.filter(
      (p) => p.right > metrics.vw + 1 || (p.parentClientWidth !== null && p.scrollWidth > p.parentClientWidth + 1)
    );
    put(
      'pre-config-no-widen',
      bad.length ? 'FAIL' : 'PASS',
      bad.length
        ? bad
            .slice(0, 3)
            .map(
              (p) =>
                `${p.selector} [scroll ${p.scrollWidth}, client ${p.clientWidth}, parent ${p.parentClientWidth}, ` +
                `right ${p.right}/${metrics.vw}, white-space:${p.whiteSpace}] (${inferSource(p.selector) ?? 'unknown file'})`
            )
            .join('; ')
        : metrics.preConfig
            .map((p) => `${p.selector} scroll ${p.scrollWidth} <= parent ${p.parentClientWidth}`)
            .join('; ')
    );
  }

  if (metrics.token) {
    const t = metrics.token;
    put(
      'token-table-no-scroll',
      t.hScroll > 1 || (t.tableRight !== null && t.tableRight > metrics.vw + 1) ? 'FAIL' : 'PASS',
      `${t.selector} ${t.scrollWidth}/${t.clientWidth} overflow-x:${t.overflowX}` +
        ` table scroll ${t.tableScrollWidth} right ${t.tableRight}/${metrics.vw} ` +
        `(${inferSource(t.selector) ?? 'unknown file'})`
    );
  }

  if (metrics.fleet.length) {
    const bad = metrics.fleet.filter((f) => f.right > metrics.vw + 1 || f.clipped > 0);
    put(
      'fleet-unclipped',
      bad.length ? 'FAIL' : 'PASS',
      bad.length
        ? bad
            .slice(0, 3)
            .map(
              (f) =>
                `${f.selector} right ${f.right}/${metrics.vw}, overflow-x:${f.overflowX}, ` +
                `${f.clipped} clipped child(ren) up to ${f.maxRight}` +
                (f.worst ? ` (worst ${f.worst.selector})` : '') +
                ` (${inferSource(f.selector) ?? 'unknown file'})`
            )
            .join('; ')
        : metrics.fleet
            .map((f) => `${f.selector} right ${f.right}/${metrics.vw}, overflow-x:${f.overflowX}, nothing clipped`)
            .join('; ')
    );
  }
}

// ---------------------------------------------------------------------------------------------
// The two interaction probes: the toast over the phone tab bar, and the runs streams.
// ---------------------------------------------------------------------------------------------
async function toastProbe(page) {
  try {
    const opener = page.locator('.row-menu summary[aria-label^="More actions for"]').first();
    await opener.scrollIntoViewIfNeeded();
    await opener.click();
    await page.locator('.row-menu-pop button', { hasText: 'Copy diagnostics' }).first().click();
    await page.locator('.toast').waitFor({ state: 'visible', timeout: 5000 });
  } catch (error) {
    return { status: 'ERROR', detail: `could not trigger a toast: ${messageOf(error)}` };
  }
  const facts = await page.evaluate(() => {
    const pick = (el) => {
      if (!el) return null;
      const r = el.getBoundingClientRect();
      const round = (n) => Math.round(n * 10) / 10;
      return { top: round(r.top), bottom: round(r.bottom), height: round(r.height) };
    };
    const toast = document.querySelector('.toast');
    return {
      toast: pick(toast),
      tabbar: pick(document.querySelector('nav.mobile-tabbar')),
      toastBottomCss: toast ? getComputedStyle(toast).bottom : null,
      toastText: toast ? (toast.textContent || '').replace(/\s+/g, ' ').slice(0, 80) : null
    };
  });
  await page
    .locator('.toast')
    .getByRole('button', { name: 'Dismiss' })
    .click()
    .catch(() => undefined);
  if (!facts.toast || !facts.tabbar) {
    return { status: 'ERROR', detail: `toast ${JSON.stringify(facts.toast)} or tab bar ${JSON.stringify(facts.tabbar)} missing` };
  }
  const overlap = round1(facts.toast.bottom - facts.tabbar.top);
  return {
    status: overlap > 1 ? 'FAIL' : 'PASS',
    detail:
      `toast bottom ${facts.toast.bottom} vs tab bar top ${facts.tabbar.top} -> ` +
      `${overlap > 1 ? `overlaps by ${overlap}px` : `clear by ${-overlap}px`}` +
      ` (toast bottom:${facts.toastBottomCss})`
  };
}

async function runProbe(page) {
  try {
    const scope = page.locator('section[aria-labelledby="tools-run"]');
    await scope.locator('#runs-command').fill('uname -a');
    await scope.getByRole('button', { name: 'Run', exact: true }).click();
    await page.locator('.runs-result').waitFor({ state: 'visible', timeout: 15000 });
    await page.waitForTimeout(150);
  } catch (error) {
    return { status: 'ERROR', detail: `could not run a command: ${messageOf(error)}` };
  }
  const pre = await page.evaluate(() => {
    const round = (n) => Math.round(n * 10) / 10;
    return [...document.querySelectorAll('.runs-stream pre')].map((el) => {
      const r = el.getBoundingClientRect();
      const parent = el.parentElement;
      return {
        scrollWidth: el.scrollWidth,
        clientWidth: el.clientWidth,
        right: round(r.right),
        parentClientWidth: parent ? parent.clientWidth : null,
        parentRight: parent ? round(parent.getBoundingClientRect().right) : null,
        whiteSpace: getComputedStyle(el).whiteSpace,
        overflowX: getComputedStyle(el).overflowX,
        lines: (el.textContent || '').split('\n').length
      };
    });
  });
  if (!pre.length) return { status: 'ERROR', detail: 'the run produced no .runs-stream pre' };
  const bad = pre.filter((p) => p.scrollWidth > p.clientWidth + 1 || p.right > windowWidthOf() + 1);
  const detail = pre
    .map(
      (p) =>
        `pre [scroll ${p.scrollWidth}, client ${p.clientWidth}, parent ${p.parentClientWidth}, ` +
        `white-space:${p.whiteSpace}, overflow-x:${p.overflowX}, ${p.lines} line(s)]`
    )
    .join('; ');
  return { status: bad.length ? 'FAIL' : 'PASS', detail };
}


/**
 * The token table is inside the Connect sheet, not on the Access page: open the sheet, switch to
 * its Clients and tokens tab, and measure the one scroller the table is drawn in.
 */
async function tokenProbe(page) {
  try {
    // Access draws the Connect sheet as a page, not a dialog: its credentials tab is the door.
    const scope = page.locator('.access-page');
    await scope.getByRole('tab', { name: 'Clients and tokens' }).click();
    await scope.locator('.token-table-scroll').waitFor({ state: 'visible', timeout: 5_000 });
  } catch (error) {
    return { status: 'ERROR', detail: `could not open the token table: ${messageOf(error)}` };
  }
  const facts = await page.evaluate(() => {
    const round = (n) => Math.round(n * 10) / 10;
    const scroller = document.querySelector('.token-table-scroll');
    const table = document.querySelector('.token-table');
    if (!scroller) return null;
    return {
      scrollWidth: scroller.scrollWidth,
      clientWidth: scroller.clientWidth,
      overflowX: getComputedStyle(scroller).overflowX,
      tableScrollWidth: table ? table.scrollWidth : null,
      tableRight: table ? round(table.getBoundingClientRect().right) : null,
      vw: window.innerWidth
    };
  });
  if (!facts) return { status: 'ERROR', detail: 'the token table scroller vanished after opening' };
  const bad = facts.scrollWidth > facts.clientWidth + 1 || (facts.tableRight !== null && facts.tableRight > facts.vw + 1);
  return {
    status: bad ? 'FAIL' : 'PASS',
    detail:
      `.token-table-scroll ${facts.scrollWidth}/${facts.clientWidth} overflow-x:${facts.overflowX} ` +
      `table scroll ${facts.tableScrollWidth} right ${facts.tableRight}/${facts.vw}`
  };
}


/**
 * `<pre class="config">` is drawn by the Connect sheet after a FLEET token is minted (a device
 * token has no config block), so the probe mints one through the form and measures the block
 * against its parent and the viewport.
 */
async function configProbe(page) {
  try {
    const scope = page.locator('.access-page');
    await scope.getByRole('tab', { name: 'Clients and tokens' }).click();
    await scope.getByRole('button', { name: 'New token', exact: true }).click();
    await scope.getByLabel('Name').fill('overflow-probe');
    await scope
      .getByRole('group', { name: 'Token scope' })
      .getByRole('button', { name: 'all machines' })
      .click();
    await scope.getByRole('button', { name: 'Create token' }).click();
    await page.locator('pre.config').waitFor({ state: 'visible', timeout: 10_000 });
  } catch (error) {
    const state = await page
      .evaluate(() => ({
        created: document.querySelector('.created-token')?.textContent?.replace(/\s+/g, ' ').slice(0, 160) ?? null,
        configs: document.querySelectorAll('pre.config').length,
        formOpen: Boolean(document.querySelector('.token-create')),
        createDisabled: [...document.querySelectorAll('button')].find((b) => b.textContent === 'Create token')?.disabled ?? null,
        scopePressed: [...document.querySelectorAll('[aria-pressed="true"]')].map((b) => b.textContent)
      }))
      .catch(() => null);
    return { status: 'ERROR', detail: `could not mint a fleet token: ${messageOf(error)} ${JSON.stringify(state)}` };
  }
  const facts = await page.evaluate(() => {
    const round = (n) => Math.round(n * 10) / 10;
    const pre = document.querySelector('pre.config');
    if (!pre) return null;
    const parent = pre.parentElement;
    const rect = pre.getBoundingClientRect();
    return {
      scrollWidth: pre.scrollWidth,
      clientWidth: pre.clientWidth,
      right: round(rect.right),
      vw: window.innerWidth,
      whiteSpace: getComputedStyle(pre).whiteSpace,
      overflowX: getComputedStyle(pre).overflowX,
      parentClientWidth: parent ? parent.clientWidth : null,
      parentRight: parent ? round(parent.getBoundingClientRect().right) : null
    };
  });
  if (!facts) return { status: 'ERROR', detail: 'the minted token drew no pre.config' };
  const bad =
    facts.right > facts.vw + 1 ||
    (facts.parentClientWidth !== null && facts.scrollWidth > facts.parentClientWidth + 1);
  return {
    status: bad ? 'FAIL' : 'PASS',
    detail:
      `pre.config [scroll ${facts.scrollWidth}, client ${facts.clientWidth}, parent ${facts.parentClientWidth}, ` +
      `right ${facts.right}/${facts.vw}, parent right ${facts.parentRight}, white-space:${facts.whiteSpace}, ` +
      `overflow-x:${facts.overflowX}]`
  };
}

let currentViewportWidth = 0;
const windowWidthOf = () => currentViewportWidth;


// ---------------------------------------------------------------------------------------------
// The run.
// ---------------------------------------------------------------------------------------------
let browser = null;
let server = null;
let currentHtml = null;

try {
  await mkdir(path.dirname(OUT_JSON), { recursive: true });
  for (const build of BUILDS) {
    const html = await readFile(build.html).catch(() => null);
    if (html === null) throw new Error(`cannot read ${build.html} — build the page at that commit first`);
    build.source = html;
    console.log(`overflow-probe: ${build.id} (${build.commit}) <- ${build.html} (${html.length} bytes)`);
  }

  const started = await startServer();
  server = started.server;
  const origin = started.origin;
  console.log(`overflow-probe: serving the pages at ${origin}/`);

  const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || process.env.CONSOLE_BROWSER;
  try {
    browser = await playwright.chromium.launch(executablePath ? { executablePath } : {});
  } catch (error) {
    throw new Error(
      `chromium.launch() failed (${messageOf(error)}). ` +
        'Set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH to a Chromium executable if the Playwright browser is not installed.'
    );
  }
  console.log(`overflow-probe: chromium ${browser.version()}`);

  for (const build of BUILDS) {
    currentHtml = build.source;
    for (const width of WIDTHS) {
      currentViewportWidth = width;
      const context = await browser.newContext({
        viewport: viewportFor(width),
        colorScheme: 'light',
        deviceScaleFactor: 1
      });
      const page = await context.newPage();
      const state = newState({ key: `${build.id}-${width}` });
      await installPage(page, state, origin);
      try {
        await boot(page, state, origin);
        await chooseMachine(page, state, 'workshop');
      } catch (error) {
        const detail = `boot failed: ${messageOf(error)}`;
        failures.push({ build: build.id, width, destination: '*', message: detail });
        console.error(`overflow-probe: ${build.id} @${width}: ${detail}`);
        for (const meta of DESTINATIONS) {
          record(build.id, width, meta.id, 'doc-no-hoverflow', 'ERROR', detail);
          record(build.id, width, meta.id, 'no-hscroll-box', 'ERROR', detail);
        }
        await context.close();
        continue;
      }
      for (const meta of DESTINATIONS) {
        state.label = meta.id;
        const entry = { build: build.id, width, destination: meta.id, checks: {}, metrics: null, error: null };
        try {
          await goTo(page, meta);
          await settle(page, state);
          const metrics = await measureState(page);
          entry.metrics = metrics;
          judgeState(entry, metrics, width, meta);

          if (meta.id === 'machines' && width <= 639) {
            const toast = await toastProbe(page);
            entry.checks['toast-clears-tabbar'] = { status: toast.status, detail: toast.detail };
            record(build.id, width, meta.id, 'toast-clears-tabbar', toast.status, toast.detail);
          }
          if (meta.id === 'device-tools' && width === 390) {
            const run = await runProbe(page);
            entry.checks['runs-stream-pre-no-widen'] = { status: run.status, detail: run.detail };
            record(build.id, width, meta.id, 'runs-stream-pre-no-widen', run.status, run.detail);
          }
          if (meta.id === 'access') {
            const token = await tokenProbe(page);
            entry.checks['token-table-no-scroll'] = { status: token.status, detail: token.detail };
            record(build.id, width, meta.id, 'token-table-no-scroll', token.status, token.detail);
          }
          if (meta.id === 'access' && width === 390) {
            const config = await configProbe(page);
            entry.checks['pre-config-no-widen'] = { status: config.status, detail: config.detail };
            record(build.id, width, meta.id, 'pre-config-no-widen', config.status, config.detail);
          }
        } catch (error) {
          entry.error = messageOf(error);
          failures.push({ build: build.id, width, destination: meta.id, message: entry.error });
          console.error(`overflow-probe: ${build.id} @${width} ${meta.id}: ${entry.error}`);
          record(build.id, width, meta.id, 'doc-no-hoverflow', 'ERROR', entry.error);
        }
        states.push(entry);
      }
      await context.close();
      console.log(`overflow-probe: ${build.id} @${width} done`);
    }
  }
} finally {
  if (browser) await browser.close();
  if (server) await stopServer(server);
}

// ---------------------------------------------------------------------------------------------
// The comparison table and the report.
// ---------------------------------------------------------------------------------------------
const comparison = [...rows.values()].map((row) => ({
  width: row.width,
  destination: row.destination,
  check: row.check,
  before: row.before?.status ?? 'MISSING',
  after: row.after?.status ?? 'MISSING',
  beforeDetail: row.before?.detail ?? null,
  afterDetail: row.after?.detail ?? null
}));

const tally = (side) => {
  const counts = { PASS: 0, FAIL: 0, SKIP: 0, ERROR: 0, MISSING: 0 };
  for (const row of comparison) counts[row[side]] = (counts[row[side]] ?? 0) + 1;
  return counts;
};
const perCheck = {};
for (const row of comparison) {
  perCheck[row.check] ??= { beforeFail: 0, afterFail: 0, beforePass: 0, afterPass: 0 };
  if (row.before === 'FAIL') perCheck[row.check].beforeFail += 1;
  if (row.after === 'FAIL') perCheck[row.check].afterFail += 1;
  if (row.before === 'PASS') perCheck[row.check].beforePass += 1;
  if (row.after === 'PASS') perCheck[row.check].afterPass += 1;
}

const summary = {
  rows: comparison.length,
  before: tally('before'),
  after: tally('after'),
  fixed: comparison.filter((row) => row.before === 'FAIL' && row.after === 'PASS').length,
  stillFailing: comparison.filter((row) => row.after === 'FAIL').length,
  newFailures: comparison.filter((row) => row.before !== 'FAIL' && row.after === 'FAIL').length,
  errorsAfter: comparison.filter((row) => row.after === 'ERROR').length,
  missingAfter: comparison.filter((row) => row.after === 'MISSING').length
};

const report = {
  generatedAt: new Date().toISOString(),
  builds: Object.fromEntries(BUILDS.map((b) => [b.id, b.commit])),
  widths: WIDTHS,
  destinations: DESTINATIONS.map((d) => d.id),
  summary,
  perCheck,
  comparison,
  states,
  failures
};
await writeFile(OUT_JSON, JSON.stringify(report, null, 2) + '\n');
console.log(`\noverflow-probe: wrote ${OUT_JSON}`);

console.log('\n== per check ==');
console.log('check'.padEnd(28) + 'before FAIL  after FAIL  before PASS  after PASS');
for (const [check, count] of Object.entries(perCheck)) {
  console.log(
    check.padEnd(28) +
      String(count.beforeFail).padEnd(13) +
      String(count.afterFail).padEnd(12) +
      String(count.beforePass).padEnd(13) +
      String(count.afterPass)
  );
}

console.log('\n== summary ==');
console.log(JSON.stringify(summary, null, 2));

const changed = comparison.filter((row) => row.before !== row.after);
console.log(`\n== changed rows (${changed.length}) ==`);
console.log('width  destination           check                        before -> after');
for (const row of changed.slice(0, 400)) {
  console.log(
    String(row.width).padEnd(7) +
      row.destination.padEnd(22) +
      row.check.padEnd(29) +
      `${row.before} -> ${row.after}`
  );
}
if (changed.length > 400) console.log(`... ${changed.length - 400} more in the JSON`);

const still = comparison.filter((row) => row.after === 'FAIL' || row.after === 'ERROR');
console.log(`\n== still failing or erroring after the fix (${still.length}) ==`);
for (const row of still) {
  console.log(`${row.width} ${row.destination} ${row.check}: ${row.after} ${row.afterDetail ?? ''}`);
}
if (failures.length) {
  console.log(`\n== navigation failures (${failures.length}) ==`);
  for (const failure of failures) console.log(`${failure.build} @${failure.width} ${failure.destination}: ${failure.message}`);
}
console.log(
  `\noverflow-probe: before FAIL ${summary.before.FAIL}, after FAIL ${summary.after.FAIL}, ` +
    `fixed ${summary.fixed}, still failing ${summary.stillFailing}, new ${summary.newFailures}`
);
