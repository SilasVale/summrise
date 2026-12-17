#!/usr/bin/env node
// The page's first evidence path: sign in, pick a device, open a pty, type, read it back.
//
//   node scripts/browser-gate.mjs
//
// The console's HTTP routes are answered by Playwright; `/mcp` is a deliberate ECHO, not a shell.
// It proves the page's write goes out and the read comes back into xterm — the seam the jsdom suite
// cannot see — while saying plainly that no device executed anything.
//
// Uses the web manifest's installed Playwright. An existing owned Chromium can be selected with
// PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH; this gate never installs a runtime or downloads a browser.
//
// Environment:
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH  the owned Chromium to launch (an explicit override always wins)
//   CONSOLE_GATE_ROOT                   where the profile and artifacts go; default is the roomiest
//                                       tmpfs (/dev/shm) when it has room, else the system tmpdir
//   CONSOLE_GATE_HTML_SHA256             optional fingerprint of dist/index.html to pin before launch
//   CONSOLE_GATE_WAIT_SCALE              default 1: integer >= 1 multiplying every wait budget (fixed
//                                       sleeps and Playwright timeouts) on a loaded host; assertions
//                                       never move; empty, non-numeric, non-finite or sub-1 is a refusal
//   CONSOLE_GATE_BOOT_TIMEOUT_MS         default 30000: the boot `/entry/identity` read's own
//                                       timeout, which CONSOLE_GATE_WAIT_SCALE then scales
//   CONSOLE_GATE_AX=1                    r48 AX pilot: +5 ax: legs + $OUT/ax evidence; unset = no CDP session, zero change

import { chromium } from 'playwright';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readdirSync, readFileSync, statfsSync, writeFileSync } from 'node:fs';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import http from 'node:http';
import { createRequire } from 'node:module';
import { cpus, freemem, homedir, loadavg, tmpdir, uptime } from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';
import { withAuthorPaintScope } from '../../../../scripts/author-paint-scope.mjs';
import { AX_ENABLED, createAxClient, axFind, axFocused, axDescendants } from './ax-tree.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const DIST_INDEX = path.join(WEB, 'dist', 'index.html');
// THE DESTINATION CONTRACT IS THE ONE INVENTORY. The A3 scene list, each scene's page h1 and each
// Device tab's tool h2 are derived from docs/superpowers/specs/layout-contract.json instead of a
// second hand-written map in this file. Read once, at startup, so a drift fails before a browser
// starts.
const LAYOUT_CONTRACT = JSON.parse(readFileSync(path.resolve(WEB, '../../../docs/superpowers/specs/layout-contract.json'), 'utf8'));
const CONTRACT_DESTINATIONS = LAYOUT_CONTRACT.navigation.destinations;
const DESTINATION_BY_SURFACE = Object.fromEntries(CONTRACT_DESTINATIONS.map((entry) => [entry.surface, entry]));
const DESTINATION_LABELS = Object.fromEntries(CONTRACT_DESTINATIONS.map((entry) => [entry.id, entry.label]));
const RAIL_LABELS = CONTRACT_DESTINATIONS.filter((entry) => entry.nav.rail).map((entry) => entry.label);
const PHONE_LABELS = LAYOUT_CONTRACT.navigation.phonePrimary.map(
  (id) => CONTRACT_DESTINATIONS.find((entry) => entry.id === id)?.label
);
const DEVICE_TAB_COUNT = CONTRACT_DESTINATIONS.filter((entry) => entry.nav.deviceTab).length;

// **WAITS SCALE WITH THE HOST; ASSERTIONS DO NOT.** On a loaded machine a correct page is slow,
// never wrong. Scaling only the wait budgets lets the gate tell "slow" from "broken" without
// weakening one assertion. Default 1 keeps CI's budgets exactly as written.
// R4: the scale is validated like the boot timeout. An empty, non-numeric or non-finite value used
// to reach Playwright as `0`/`NaN` — an infinite wait or a busy poll in waitForCondition — and a
// sub-1 value shortened every budget (a weakened gate). Only an integer >= 1 is accepted; unset
// defaults to 1, so CI (which never sets it) keeps its exact budgets.
const WAIT_SCALE = (() => {
  const raw = process.env.CONSOLE_GATE_WAIT_SCALE;
  if (raw === undefined) return 1;
  const value = Number(raw);
  if (!Number.isFinite(value) || !Number.isInteger(value) || value < 1) {
    console.error(
      `browser-gate: CONSOLE_GATE_WAIT_SCALE must be an integer >= 1 (got ${JSON.stringify(raw)}); ` +
        'refusing to run with an empty, non-numeric, non-finite or sub-1 wait budget'
    );
    process.exit(2);
  }
  return value;
})();
const waitBudget = (ms) => Math.round(ms * WAIT_SCALE);
// R1: the boot `/entry/identity` read is the one wait that decides whether the page loaded at all,
// so it has its own configurable timeout (still scaled by CONSOLE_GATE_WAIT_SCALE).
const BOOT_IDENTITY_TIMEOUT_MS = (() => {
  const value = Number(process.env.CONSOLE_GATE_BOOT_TIMEOUT_MS ?? 30_000);
  return Number.isFinite(value) && value > 0 ? value : 30_000;
})();

// R8: record the host a run happened on. The load analysis had 17 of 22 failures with UNKNOWN load;
// these facts go into `inputs.json`/`rendered.json` and the log header so attribution never has to
// rely on a second-hand table.
function hostFacts() {
  return { loadavg: loadavg(), cpus: cpus().length, freeMem: freemem(), uptime: uptime() };
}
const formatLoad = (values) => values.map((value) => value.toFixed(2)).join(' ');

// THE PROFILE BELONGS WHERE THE DISK IS NOT THE BOTTLENECK. Chrome writes thousands of small cache
// files while it starts; on an IO-starved host that is minutes of wall time per launch. So an
// explicit CONSOLE_GATE_ROOT stays authoritative, and otherwise the roomiest tmpfs is preferred over
// the disk. The profile lives under this root, which is what makes the user-data-dir memory-backed.
function gateRoot() {
  const name = `console-browser-gate-${process.pid}-${Date.now()}`;
  if (process.env.CONSOLE_GATE_ROOT) return path.resolve(process.env.CONSOLE_GATE_ROOT);
  try {
    const shm = statfsSync('/dev/shm');
    if (shm.bavail * shm.bsize > 1 << 30) return path.join('/dev/shm', name);
  } catch {}
  return path.join(tmpdir(), name);
}
const OUT = gateRoot();

// THE BROWSER IS FOUND BEFORE IT IS BLAMED. An explicit PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH wins,
// then Playwright's own installed answer, then the newest intact revision in its cache. This gate
// never installs a runtime or downloads a browser, and it never silently picks a broken binary.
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
const TOKEN = 'browser-gate-operator-token';
const MARKER = 'gate-marker-7f3a';

// The second pty's stream stands in for a device whose ring no longer holds the page's cursor: it
// refuses the first connection with the device's too-old sentence. The page must then PAGE the
// retained output with `terminal.read`'s `limit` (answered by the MCP stub below), draw the page,
// and only then subscribe again at the cursor that page reached. The stream at that reached cursor
// carries nothing: the retained bytes came from the limited read, not from the subscribe frame.
const RETAINED_SESSION = 'gate-pty-2';
const RETAINED_FROM = 1024;
const RETAINED_TEXT = 'gate-retained-after-drop\r\n';
const RETAINED_END = RETAINED_FROM + RETAINED_TEXT.length;

const require = createRequire(import.meta.url);
if (!existsSync(EXECUTABLE)) {
  throw new Error('browser-gate: no installed Chromium; set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH to an existing owned browser');
}

const ICON_PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=',
  'base64'
);

// The page's favicon links are real requests: Chromium asks for the 16 and 32 px tab icons as
// well as the 128 px one. The fixture serves the same files the console does, so a request the
// browser makes is never reported as an unhandled fixture request.
const ICON_FILES = {
  '/favicon.ico': 'icon.png',
  '/assets/icon.png': 'icon.png',
  '/assets/icon-16.png': 'icon-16.png',
  '/assets/icon-32.png': 'icon-32.png'
};
const ICONS = new Map(await Promise.all(Object.entries(ICON_FILES)
  .map(async ([urlPath, file]) => [urlPath, await readFile(path.resolve(WEB, '../assets', file))])));

const indexHtml = await readFile(DIST_INDEX).catch((error) => {
  console.error(`browser-gate: cannot read ${DIST_INDEX}: ${error.message}`);
  console.error('browser-gate: build the page first: cd device/console-page/web && npm run build');
  process.exit(2);
});

const htmlHash = createHash('sha256').update(indexHtml).digest('hex');
if (process.env.CONSOLE_GATE_HTML_SHA256 && process.env.CONSOLE_GATE_HTML_SHA256 !== htmlHash) {
  throw new Error(`browser-gate: HTML changed before launch: ${htmlHash}`);
}
const startedAt = new Date().toISOString();
const hostAtStart = hostFacts();
const inputs = {
  fixture: 'HTTP/MCP echo; no real PTY or native capture',
  html: DIST_INDEX,
  htmlSha256: htmlHash,
  gateSha256: createHash('sha256').update(await readFile(fileURLToPath(import.meta.url))).digest('hex'),
  node: process.version,
  playwright: require.resolve('playwright'),
  playwrightVersion: require('playwright/package.json').version,
  executable: EXECUTABLE,
  pid: process.pid,
  startedAt,
  loadavg: hostAtStart.loadavg,
  cpus: hostAtStart.cpus,
  freeMem: hostAtStart.freeMem,
  uptime: hostAtStart.uptime
};
// R8: the end of the run is recorded beside its start, once, on every path (normal, catch, and the
// uncaught handlers).
let inputsFinalized = false;
function finalizeInputs() {
  if (inputsFinalized) return;
  inputsFinalized = true;
  inputs.endedAt = new Date().toISOString();
  inputs.endLoadavg = loadavg();
}
console.log(
  `browser-gate: start ${inputs.startedAt} — loadavg ${formatLoad(inputs.loadavg)} on ${inputs.cpus} ` +
    `cpus, ${Math.round(inputs.freeMem / 1048576)} MiB free, uptime ${Math.round(inputs.uptime)} s, ` +
    `WAIT_SCALE ${WAIT_SCALE}, pid ${inputs.pid}`
);

// These measurements come from active production-built DOM. They do not inspect CSS source or
// silently count an empty/failed page as coverage. Every caller first waits for its own ready content.
const rendered = [];
// R1: a failure summary is written into rendered.json when the catch (or an uncaught handler) wins,
// so the evidence says WHY the run stopped instead of only that it did. `artifactsWritten` keeps a
// late rejection during teardown from overwriting a complete rendered.json. The handlers are
// installed before the browser launches so even a launch timeout leaves rendered.json behind (the
// old uncaught path wrote none).
let failureSummary = null;
let artifactsWritten = false;
function writeUncaughtFailure(source, error) {
  const message = error instanceof Error ? error.message : String(error);
  if (artifactsWritten) {
    console.error(`browser-gate: UNCAUGHT (${source}) after artifacts were written — ${message}`);
    process.exit(1);
  }
  failureSummary ??= {
    source,
    message,
    stack: error instanceof Error ? (error.stack ?? null) : null,
    at: new Date().toISOString()
  };
  console.error(`browser-gate: UNCAUGHT (${source}) — ${message}`);
  try {
    finalizeInputs();
    mkdirSync(OUT, { recursive: true });
    writeFileSync(
      path.join(OUT, 'rendered.json'),
      JSON.stringify(
        { inputs, passed: false, checks: rendered, failure: { ...failureSummary, uncaught: true, source } },
        null,
        2
      ) + '\n'
    );
    writeFileSync(path.join(OUT, 'inputs.json'), JSON.stringify(inputs, null, 2) + '\n');
  } catch (writeError) {
    console.error(`browser-gate: could not write rendered.json after ${source}: ${writeError.message}`);
  }
  process.exit(1);
}
process.on('uncaughtException', (error) => writeUncaughtFailure('uncaughtException', error));
process.on('unhandledRejection', (reason) => writeUncaughtFailure('unhandledRejection', reason));

// **THE CLOCK IS PINNED TO NOON, BECAUSE THE FIXTURE IS REASONED ABOUT IN LOCAL DAYS.** Found by running
// this gate at 00:09: the 75 historic lines sit ONE SECOND INTO the local day, and the `Last hour` leg
// asks for `[now-1h, now)`. At any hour after 01:00 that window cannot contain them, so the answer holds
// the two recent lines and the page draws two. Between midnight and 01:00 the window spans the day's
// boundary: the answer holds 77, the table draws 60, and the leg fails on a CALENDAR rather than on a
// defect. The gate used to read `Date.now()`, which meant it tested a different page every hour.
//
// **A FIXED CLOCK IS NOT A FAKE RESULT.** Every fixture line is still derived from `NOW`; the page still
// computes its own labels and windows from its own `Date`; the legs still assert what the product draws.
// What changes is that the gate no longer moves under itself. Noon is the hour furthest from both
// midnight boundaries, so every window the gate asks for sits wholly inside one day.
const NOW = (() => {
  const at = new Date();
  at.setHours(12, 0, 0, 0);
  return at.getTime();
})();
const DEVICE = {
  // The live fleet's ids are 64 hex and the Connect sentence carries one in a URL: with a short
  // fixture id the phone's sheet fitted, and audit-41 F3's clipping could not be measured.
  id: '4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687',
  name: 'DESKTOP-9VH92BJ',
  online: true,
  version: '0.3.42',
  // A machine that offers services, so the picker's service chips are real targets in the gate.
  services: ['console', 'terminal', 'files', 'web'],
  last_seen_ms: NOW,
  last_frame_ms: NOW - 12_000,
  // The local day this machine's audit fixture holds. It is filled in from `TODAY_CLIENT` below,
  // because the fixture's two recent lines can be yesterday in the first minutes after midnight;
  // the fleet row and the hub's day line must both say the day the gate actually serves.
  today: { client_calls: 0, failed: 0 },
  // The attempt before this channel: a count and a reason, and no moment of its own. The row must
  // not draw a sentence about it (C9), so the gate carries the measured one and asserts it is absent.
  last_attempt: {
    attempts: 1,
    reason: 'the console accepted the channel and then dropped it'
  },
  // The device's own update story, so the gate photographs the verdict line beside the state line
  // and the a11y audit measures the same row.
  update: {
    current: '0.3.42',
    verdict: { outcome: 'ok', detail: 'started 0.3.42' },
    last_update: { to: '0.3.43', outcome: 'refused', at_ms: NOW - 60_000 },
    // The device's last check, and what woke it. The Machine tab's update line must draw this
    // rather than treating the refused target as the current one.
    last_check: { at_ms: NOW - 20 * 60_000, trigger: 'channel' }
  },
  // The console's own channel pair: this machine's channel closed and reopened 41 minutes later.
  // The recovery line beside the start says how long it was gone (audit-44 F12); its pair is the
  // proven gap, not the device's journal (which this fixture leaves to the boot entry above).
  last_outage: { away_ms: 41 * 60_000, back_at_ms: NOW - 2 * 60 * 60_000 },
  // The platform the run form chooses its example from. Only `os` and the boot journal are here:
  // the form needs the OS fact, and the journal's newest entry is the moment this process started,
  // which is what makes the refused answer at NOW - 60 s belong to it (ITEM 5).
  host: {
    // **WHAT THE MACHINE IS (audit-44 F8).** The frame's own release/architecture/core facts; the
    // Machine tab must print them above Memory.
    os: { name: 'Windows', release: 'Windows 11', version: '10.0.26100', arch: 'x86_64' },
    cpu: { cores: 12, percent_used: 6 },
    // The per-user helper registered in session 2, and session 2 is disconnected: the Screen page
    // must state that before the press instead of inviting the measured `os error 5`.
    sessions: [
      { id: 0, state: 'disconnected' },
      { id: 2, user: 'Administrator', state: 'disconnected' },
      { id: 5, state: 'connected' }
    ],
    helper: { registered: true, pid: 4812, session: 2 },
    restarts: [{ at_ms: NOW - 60 * 60_000, version: '0.3.42', channel: 'stable', pid: 4200 }],
    // The launcher's current generation carries the channel the update line names when the fleet
    // reports one. No other surface in this gate needs the launcher's update block.
    update: {
      current: { version: '0.3.42', channel: 'stable' },
      previous: null,
      pending: null,
      last_swap: null,
      repairs: []
    }
  }
};
// THE OFFLINE ROW'S AGE. The measured DESKTOP-14RJCR8 case: no frame since the console restarted,
// the registry's last channel open is older than the close, and the pair in `last_outage` belongs to
// an earlier one-second absence. The row must age the silence from `last_left_ms` — 1 h 49 m — at
// both widths; the menu must not date the stale pair.
const OFFLINE_DEVICE = {
  id: 'gate-asleep-0123456789abcdef',
  name: 'DESKTOP-14RJCR8',
  online: false,
  version: '0.3.42',
  last_seen_ms: NOW - 2 * 60 * 60_000,
  // The quiet machine's day at zero failures: the row states the calls and omits `· 0 failed`.
  today: { client_calls: 11, failed: 0 },
  // 108 m 30 s, so the rounded row reads "1h 49m" for the gate's whole run (its two widths are read
  // minutes apart, and a fixture exactly on 109 m would tick to 1h 50m between them).
  last_left_ms: NOW - (109 * 60_000 - 30_000),
  last_outage: {
    away_ms: 1_009,
    back_at_ms: NOW - 2 * 60 * 60_000 - 12 * 60_000
  },
  // The measured hub notice: the machine is offline and the console's last attempt failed after
  // the channel was accepted. At 390 the reason used to be cut to one line with an ellipsis.
  last_attempt: {
    attempts: 1,
    reason: 'the console accepted the channel and then dropped it'
  }
};
// The third machine: the fleet compares more than two rows, and this one's day has a failure. It
// carries no update story, so its row stays the measured 45 px at 1440 — the height the day must not
// add to.
const QUIET_DEVICE = {
  id: 'gate-quiet-0123456789abcdef',
  name: 'DESKTOP-CPH4KB2',
  online: true,
  version: '0.3.42',
  last_seen_ms: NOW - 30_000,
  last_frame_ms: NOW - 30_000,
  today: { client_calls: 84, failed: 2 },
  host: null
};
// **THE MEASURED HUB WINDOW HAS ITS OWN MACHINE.** The end of the gate opens this machine's hub to
// prove the sentence the hub states is the 974 rows its fold and two chips can reach — 283 client
// calls, 580 console reads and 111 rows no caller was recorded for — under a 1000-line window whose
// remaining 26 fetched lines are 9 channel boundaries and 17 repeated keys. The day's 283 calls are
// the number its fleet row states, so the page and the fleet compare agree.
const BIG_DEVICE = {
  id: 'gate-bigwindow-0123456789abcdef',
  name: 'DESKTOP-7QK3MN2',
  online: true,
  version: '0.3.42',
  last_seen_ms: NOW - 45_000,
  last_frame_ms: NOW - 45_000,
  today: { client_calls: 283, failed: 0 },
  host: null
};
// **THE INSTALLER THE CONSOLE WAS GIVEN.** The item's door is a same-origin link, so the gate
// stubs the facts the page reads once and never follows the download: the assertion is that the
// fleet's zero state offers the file the console holds, with the numbers the route answered.
const INSTALLER = {
  available: true,
  filename: 'SummriseSetup-0.3.280.exe',
  version: '0.3.280',
  size_bytes: 6_638_339,
  sha256: '26d39c12' + 'ab'.repeat(28)
};
const INSTALLER_SENTENCE =
  'No installer is published for this console yet. Install it from the release, then add the machine for its enrollment command.'
const RUN = {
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
};
// **THE LONG COMMAND IS THE AUDIT'S SHAPE.** The measured record was a 4,590-character
// `powershell.exe -NoProfile -EncodedCommand …` line: 1,190 px of a 1,551 px card at 1440 and
// 1,866 px of 2,299 px at 390, with Exit/Duration/Started starting at y 1,393/2,114. The history
// truncates it to `shortCommand`'s 110 characters; the record now paints the same short form with
// the facts above it, and the full line is behind `Show full command`.
const LONG_PAYLOAD = 'JABF' + 'A'.repeat(4_544);
const LONG_LINE = 'powershell.exe -NoProfile -EncodedCommand ' + LONG_PAYLOAD;
// `shortCommand`'s shape: the first 109 characters and one ellipsis.
const LONG_SHORT = LONG_LINE.slice(0, 109) + '…';
const LONG_RUN = {
  id: 'r-2',
  command: 'powershell.exe',
  args: ['-NoProfile', '-EncodedCommand', LONG_PAYLOAD],
  cwd: 'C:\\Users\\operator',
  exit_code: 1,
  timed_out: false,
  duration_ms: 61_000,
  started_at_ms: NOW - 3 * 60 * 60_000,
  stdout_bytes: 2048,
  stderr_bytes: 12
};
if (LONG_LINE.length !== 4_590) {
  throw new Error(`the gate's long fixture is ${LONG_LINE.length} characters, not the audit's 4,590`);
}
if (LONG_SHORT.length !== 110) {
  throw new Error(`the gate's short fixture is ${LONG_SHORT.length} characters, not 110`);
}
// The machine's one Tools answer needs a plugin row beside the catalogue; without `plugins.list` the
// page would show the older-build sentence, which is a different thing to photograph.
const PLUGIN = {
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
// THE RECORD'S TWO AUDIENCES. The run is an AI client's call, five minutes old; the console's own
// `terminal.list` read is twenty seconds old. The Now band must stay Quiet with only the latter
// recent, and both rows stay in the table with the console's marked.
const AUDIT_LINE = {
  ts_ms: NOW - 5 * 60_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: null,
  tool: 'runs.exec',
  detail: 'run r-1 exited 0 in 42 ms',
  status: 200,
  caller: 'client'
};
const CONSOLE_LINE = {
  ts_ms: NOW - 20_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: null,
  tool: 'terminal.list',
  detail: null,
  status: 200,
  caller: 'console'
};
// **THE HUB'S DAY IS WIDER THAN ONE SCREEN.** These 75 lines are today's at any hour — they sit one
// second into the local day, and the distinct tool names keep them distinct even at one instant.
// Three of them are client calls, so the day line counts four with the recent call above; the rest
// are the console's own reads, which the Now band must not count and Activity still draws.
const DAY_START = new Date(NOW);
DAY_START.setHours(0, 0, 0, 0);
const HISTORIC_LINES = Array.from({ length: 75 }, (_, index) => ({
  ts_ms: DAY_START.getTime() + 1_000,
  kind: 'mcp',
  device_id: DEVICE.id,
  token_id: null,
  tool: index < 3 ? `runs.${index}` : `history.${index}`,
  detail: null,
  status: 200,
  caller: index < 3 ? 'client' : 'console'
}));
// The fixture's own day counts, derived from its clock. The two recent rows are today except in the
// minutes after local midnight, so every expected number is computed instead of hardcoded: the hub's
// day line counts the client calls, and Activity draws every row.
const FIXTURE_LINES = [CONSOLE_LINE, AUDIT_LINE, ...HISTORIC_LINES];
const TODAY_LINES = FIXTURE_LINES.filter((line) => line.ts_ms >= DAY_START.getTime());
const TODAY_CLIENT = TODAY_LINES.filter((line) => line.caller === 'client').length;
// The rail leg below adds one live client call to this page; it is in the same window Activity
// merges, so the count it asserts is updated at that leg rather than assumed forever.
let ALL_CLIENT = FIXTURE_LINES.filter((line) => line.caller === 'client').length;
// One day, one number: the fleet's `today` is the day this fixture's `/audit/day` would answer.
DEVICE.today = { client_calls: TODAY_CLIENT, failed: 0 };
// The rail leg publishes one live client write stamped now, newer than every fixture client call
// (including in the five minutes after midnight), so it is the first row a narrowed list draws.
const LIVE_CLIENT_TEXT = 'Typed npm test into a terminal';
// **THE MEASURED WINDOW: 1004 FETCHED, 974 ACTIVITY DRAWS.** A 1000-line answer for BIG_DEVICE:
// 9 channel boundaries, 17 repeated keys, and 974 rows the record draws — 283 client calls, 580
// console reads and 111 rows no caller was recorded for. All of it inside today's first twenty
// minutes, so the day filter keeps every row at any hour the gate runs.
const BIG_CLIENT = 283;
const BIG_CONSOLE = 580;
const BIG_UNATTRIBUTED = 111;
const BIG_BOUNDARIES = 9;
const BIG_REPEATS = 17;
const BIG_DRAWABLE = BIG_CLIENT + BIG_CONSOLE + BIG_UNATTRIBUTED;
let bigTs = DAY_START.getTime() + 1_000 * (BIG_CLIENT + BIG_CONSOLE + BIG_UNATTRIBUTED + BIG_BOUNDARIES + 1);
const bigLine = (overrides) => ({
  ts_ms: (bigTs -= 1_000),
  kind: 'mcp',
  device_id: BIG_DEVICE.id,
  token_id: null,
  detail: null,
  status: 200,
  caller: 'client',
  ...overrides
});
const BIG_UNIQUE = [
  ...Array.from({ length: BIG_BOUNDARIES }, (_, index) =>
    bigLine({
      caller: 'console',
      tool: index % 2 === 0 ? 'device.left' : 'device.joined',
      sentence: "The console's channel boundary"
    })
  ),
  ...Array.from({ length: BIG_CONSOLE }, (_, index) =>
    bigLine({ caller: 'console', tool: `big.console.${index}`, sentence: `Console read ${index}` })
  ),
  ...Array.from({ length: BIG_CLIENT }, (_, index) =>
    bigLine({ caller: 'client', tool: `big.client.${index}`, sentence: `Client call ${index}` })
  ),
  ...Array.from({ length: BIG_UNATTRIBUTED }, (_, index) =>
    bigLine({
      caller: undefined,
      tool: `big.unknown.${index}`,
      sentence: `Unattributed ${index}`
    })
  )
];
const BIG_WINDOW_LINES = [
  ...BIG_UNIQUE,
  // Lines the file wrote twice: the same instant, tool and status, so the merge draws each once.
  ...BIG_UNIQUE.slice(BIG_BOUNDARIES, BIG_BOUNDARIES + BIG_REPEATS).map((line) => ({ ...line }))
];
if (BIG_WINDOW_LINES.length !== 1000 || BIG_DRAWABLE !== 974) {
  throw new Error(
    `the measured hub fixture is ${BIG_WINDOW_LINES.length} fetched / ${BIG_DRAWABLE} drawable`
  );
}
// The whole registry, not the selected machine's slice: one token for this machine, one for a
// machine the gate never selects, and one aggregate. The Tokens leg counts the rows against this.
// **THE AGGREGATE IS THE AUDIT'S THREE-MACHINE SHAPE.** At 390 its scope chip was 337 px and the
// name cell 0 px, so `zss-harness-20261106-fleet` broke into a 26 x 176 px sliver and the row
// stood 414 px tall. The phone card must give the name the card's width and put that scope
// sentence under it, so the fixture carries three enrolled machine names and the measured name.
const TOKENS = [
  {
    id: 'gate-token-on-gate-device',
    name: 'gate-laptop',
    kind: 'device',
    device_id: DEVICE.id,
    tools: ['files.read', 'terminal.read'],
    allow_destructive: false,
    created_at_ms: NOW - 2 * 60 * 60_000,
    // The date cells' three shapes: a used moment, an expiring token, and (below) a token with
    // neither, which must keep `never used` / `never`. The gate pins their ISO text and titles.
    last_used_ms: NOW - 90 * 60_000,
    expires_at_ms: NOW + 30 * 86400_000
  },
  {
    id: 'gate-token-elsewhere',
    name: 'attic-ops',
    kind: 'device',
    device_id: 'gate-device-attic-0123456789',
    tools: ['runs.list'],
    allow_destructive: false,
    created_at_ms: NOW - 3 * 60 * 60_000,
    last_used_ms: NOW - 3 * 86400_000,
    expires_at_ms: NOW + 90 * 86400_000
  },
  {
    id: 'gate-token-fleet',
    name: 'zss-harness-20261106-fleet',
    kind: 'fleet',
    device_id: '',
    device_ids: [DEVICE.id, QUIET_DEVICE.id, BIG_DEVICE.id],
    tools: ['files.read', 'runs.exec'],
    allow_destructive: true,
    created_at_ms: NOW - 4 * 60 * 60_000
  }
];
// Long Unicode is operator data in the existing UI, not an invented Console locale.
const LONG_UNICODE = 'Verification evidence — retain the complete machine record / 验证记录：保留完整的设备事实与操作结果。'.repeat(3);
const MEMORY = [{ id: 'gate-memory', title: LONG_UNICODE, content: LONG_UNICODE,
  tags: ['gate-fixture', '双语记录'], namespace: 'operator', source: 'gate-fixture',
  created_at: Math.floor(NOW / 1000), updated_at: Math.floor(NOW / 1000), deleted: false }];
const WATCH = { id: 'gate-watch', kind: 'http', host: 'service.example.test', port: 19000,
  path: '/health', interval_ms: 15000, expect: '',
  summary: { probes: 4, up: 3, down: 1, up_pct: 75, up_now: true, since_ms: NOW - 15000,
    latency: 1, drops: 1, last_status: 200, last_expect_ok: true }, series: [] };
// B0 canonical wire: forward.list answers a FLAT array of flat rows, not {rules:[{state:{…}}]}.
const FORWARDS = [{ name: LONG_UNICODE, listen: '127.0.0.1:19001',
  target: 'service.example.test:19000', via: 'operator@gateway.example.test:22',
  listening: true, since_ms: NOW - 60000, attempts: 1, connections: 3, last_error: null }];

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
// The registry's destructive flags: the fleet form has no machine to ask, so this is the count it
// must read. Two of the eight tools change the machine.
const DESTRUCTIVE_TOOLS = new Set(['terminal.create', 'terminal.write']);

// The only state the gate needs: whether the operator signed in, whether a pty was opened, what the
// page wrote, and whether the echo has been handed back.
const state = {
  signedIn: false,
  /** Whether the page is expected to draw a refused sign-in: its 401 is under test, not a fault. */
  refuseSignIn: false,
  /** R4: whether the browser has logged that deliberate 401's resource error yet (waited for, not slept for). */
  refusedSignInLogged: false,
  opened: false,
  writes: '',
  echoed: false,
  cursor: 0,
  /** How many `browser.open` calls the page made. A deep link must add none: it only prefills. */
  browserOpens: 0,
  /** Whether the page subscribed to the session's stream: the push path, not the polling one. */
  streamOpened: false,
  /** How many ptys the page opened, so the retained-start session has an id of its own. */
  created: 0,
  /** How many `terminal.write` calls the page made; the session card joins their evidence. */
  writeCalls: 0,
  /** How many `terminal.screen` calls the page made; the session card's snapshot is on demand. */
  screenReads: 0,
  /** What the stream has already echoed, so a reconnecting client is not told twice. */
  streamEchoed: false,
  /** How many times the retained-start stream refused a cursor as older than its ring. */
  oldCursorRefusals: 0,
  /** How many limited reads the page made, and the first cursor one asked for. */
  limitedReads: 0,
  limitedFrom: null,
  /** The `from` the page resumed the stream at. */
  retainedFrom: null,
  /** How many `/audit?from=&to=` requests the page made, and the last one's moments and count. */
  rangeRequests: 0,
  lastRange: null,
  /** How many `/audit/export` requests the page made, and the bounds the last one asked for. */
  exportRequests: 0,
  lastExport: null,
  /** Whether the next `/audit/export` is answered as a refusal (the alert's state). */
  refuseExport: false,
  /**
   * How many times the page asked the retired `/fleet/<id>/tools` live catalogue (D1/O21). The
   * page's one catalogue is `GET /tools` (and the embedded fallback), so this must stay 0.
   */
  fleetToolsRequests: 0,
  /** Whether the console's deployment staged an installer, and how often the page asked. */
  installerAvailable: true,
  installerRequests: 0,
  /** R37: the workspace profile the Access page reads, and the grants the two writes change. */
  workspacePolicy: 'open',
  workspaceGrants: [],
  /** Whether `/fleet` answers 500: the failed read whose one statement the last leg measures. */
  failFleet: false,
  /**
   * How long `/fleet` is HELD, in ms. Zero answers immediately; a hold is the only way to see the loading atom
   * rendered, because a skeleton exists for exactly as long as a read is out.
   */
  fleetDelayMs: 0,
  /** Whether `POST /enroll` answers 500: the action failure that draws the shell banner. */
  failEnroll: false,
  /** C6 restart leg: `/health`'s uptime when set, so the page derives a console start inside the fixture gap. */
  c6HealthUptimeS: null
};

/**
 * The page's hidden work session and transaction (B2b).
 *
 * The operator's `terminal.create` (no goal) still increments `state.created` and owns the
 * `gate-pty-N` ids the gate's terminal legs assert. The page's umbrella passes a goal; it is a
 * separate id sequence, so the hidden session is listed by `terminal.list` (as a real device would
 * list it) without disturbing the operator session counts, and the page's own filter must keep it
 * out of tabs, auto-attach and the Sessions list.
 */
const work = { seq: 0, sessions: new Map(), txns: new Map(), listed: 0 };
const REQUIRED_NO_SESSION = new Set([
  'browser.close', 'browser.eval', 'browser.navigate', 'browser.open', 'browser.screenshot',
  'browser.shutdown', 'files.list', 'files.mkdir', 'files.read', 'files.write', 'host.restart',
  'memory.list', 'memory.search', 'monitor.add', 'monitor.probe', 'monitor.remove', 'plugins.add',
  'plugins.logs', 'plugins.remove', 'plugins.restart', 'runs.exec', 'screen.capture',
  'system.net_test', 'system.process_kill'
]);
const SESSION_REQUIRED = (name) =>
  `${name}: session_required: this call must ride a session: create one with \`terminal.create\`, then \`txn.begin {session, purpose}\` and pass \`txn\` on calls that name no session`;

/**
 * The local calendar day for the lines one route serves, by the page's four buckets.
 *
 * The gate's `/audit/day` answers this, so Activity's header counts the same day the console would;
 * a channel boundary is not a call, a poll is its own bucket, and a failure is status 400+ or a
 * JSON-RPC error carried inside a 200.
 */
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
    if (line.tool === 'device.left' || line.tool === 'device.joined') continue;
    const failed =
      Number(line.status) >= 400 ||
      line.ok === false ||
      String(line.detail ?? '').startsWith('jsonrpc error');
    if (line.kind === 'poll') {
      day.poll += 1;
      if (failed) day.poll_failed += 1;
    } else if (
      line.caller === 'client' ||
      (line.caller == null && line.token_id != null)
    ) {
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
 * The page's range words for two instants: `09:00–17:00 of 2026-11-05`, or both ends when the range
 * crosses a local midnight (`2026-11-06 23:30 – 2026-11-07 00:30`).
 *
 * The range is the request's two moments, so the gate names those instead of assuming one date. At
 * 00:30 `Last hour` is an hour wide across two local days; in the first hour after midnight a
 * single-date shape would reject a sentence the page is right to draw.
 */
function rangeText(from, to) {
  const pad = (value) => String(value).padStart(2, '0');
  const clock = (ms) => {
    const at = new Date(ms);
    return `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  };
  const day = (ms) => {
    const at = new Date(ms);
    return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
  };
  const first = new Date(from);
  const last = new Date(to);
  const sameDay =
    first.getFullYear() === last.getFullYear() &&
    first.getMonth() === last.getMonth() &&
    first.getDate() === last.getDate();
  return sameDay
    ? `${clock(from)}–${clock(to)} of ${day(from)}`
    : `${day(from)} ${clock(from)} – ${day(to)} ${clock(to)}`;
}

/** The one route that is a stream: the page subscribes to it and the device's bytes arrive on it. */
const streamRoute = /^\/terminal\/[^/]+\/[^/]+\/stream$/;

/** The open `/events` responses: a leg below pushes one started and one finished frame. */
const eventStreams = new Set();

/** Write one SSE frame to every page watching the activity stream. */
function pushEvent(name, data) {
  for (const stream of eventStreams) {
    stream.write(`event: ${name}\ndata: ${JSON.stringify(data)}\n\n`);
  }
}

/**
 * **THE LINE THE SESSION CARD MUST JOIN IS SPLIT BY THE PAGE, NOT BY A RACE WITH THE CLOCK.**
 *
 * The first `terminal.write` answer is held until the gate has typed the whole marker into xterm:
 * the first chunk leaves at once, everything typed behind it waits in the page's own batcher, and
 * the remainder leaves as the next write when the held answer lands. The old fixed 400 ms hold
 * raced the typing speed — a loaded host could deliver keys so slowly that the first write's row
 * and the rest straddled the product's `WRITE_BURST_MS`, and the card then drew only the tail,
 * `ate-marker-7f3a`. This hold is a handshake, not a timer.
 *
 * The rows of one such typed line are stamped from the burst's own instant: the first row when its
 * held answer is released (the console publishes a call's live row on completion), the next write
 * one millisecond later, and the other-actor leg's client row two milliseconds later. The product
 * defines one line by writes published within `WRITE_BURST_MS`; a fixture whose rows straddle that
 * bound because the host was busy is testing the host, not the join. The bound itself is covered
 * by the session-card and console-logic unit tests.
 */
let releaseHeldWrite = () => {};
const heldWrite = new Promise((resolve) => { releaseHeldWrite = resolve; });
/** The burst's instant, taken when the first held answer is released; null before that. */
let writeBurstAt = null;

const unhandledRequests = [];
/** How many bounded `runs.status` reads the recovery case's one "Check status" press made. */
let statusReads = 0;
// The disclosure assertions read the one contract instead of keeping a second copy of the
// sentences here. Variants resolve from the same on-disk sentinels as scripts/check-run-limits.mjs.
const RUN_LIMIT_FIXTURE = JSON.parse(
  readFileSync(path.resolve(WEB, '../../../device/run-limits/v1.json'), 'utf8')
);
const RUN_LIMIT_VARIANTS = {
  dedupe: existsSync(path.resolve(WEB, '../../../device/device/src/runs_dedupe.rs'))
    ? 'durable512'
    : 'bootScoped64',
  exit: existsSync(path.resolve(WEB, '../../../device/device/src/runs_pending.rs'))
    ? 'supervisor'
    : 'detached',
  worker: existsSync(path.resolve(WEB, '../../../device/device/src/runs_pending.rs'))
    ? 'typedRefusal'
    : 'threadFallback'
};
const json = (body, status = 200) => ({ status, body });
/** A reply that is not JSON: the export's JSON Lines body and its download headers. */
const ndjson = (body, headers, status = 200) => ({ status, body, raw: body, headers });
const bodyOf = (request) => {
  try {
    return request.postDataJSON() ?? {};
  } catch {
    return {};
  }
};

// Additional A3 seam data are local, synthetic UI fixtures; never a real credential/device.
const a3Fixture = { extraFleet: [], tokens: [], lastMint: null };
// R37: the workspace view the Access page reads on mount. It is the whole answer every workspace
// route gives, so the fixture's two writes return it too, after changing the one field they own.
const workspaceFixture = () => ({
  id: 'gate-workspace-0001',
  name: 'Gate workspace',
  policy: state.workspacePolicy,
  principals: 2,
  granted: [...state.workspaceGrants]
});
/**
 * GET counts by pathname, for the realtime leg near the end of this file: a pushed event must
 * update the page without a poll in disguise, so that leg compares these before and after a wait
 * that is longer than the five-second sampler this page used to run.
 */
const requestCounts = new Map();
const countOf = (pathname) => requestCounts.get(pathname) ?? 0;

function apiReply(request, url) {
  const method = request.method();
  const pathname = url.pathname;
  if (method === 'GET') requestCounts.set(pathname, countOf(pathname) + 1);

  if (method === 'POST' && pathname === '/auth') {
    if (bodyOf(request).token !== TOKEN) return json({ error: 'invalid_token' }, 401);
    state.signedIn = true;
    return json({ token: TOKEN, expires_at_ms: NOW + 60 * 60 * 1000 });
  }
  if (method === 'GET' && pathname === '/session') {
    return json(
      state.signedIn
        ? { authenticated: true, email: 'operator@gate.test', via: 'token' }
        : { authenticated: false, access: { configured: false } }
    );
  }
  if (method === 'POST' && pathname === '/logout') {
    state.signedIn = false;
    // The console's contract: 200 and a JSON body. `access_logout` is the edge's logout URL to
    // follow after the console's own cookie is cleared; null when there is no edge.
    return json({ access_logout: null });
  }
  if (method === 'GET' && pathname === '/health') {
    return json({
      status: 'ok', devices: 1, online: 1, version: 'browser-gate',
      ...(state.c6HealthUptimeS === null ? {} : { uptime_s: state.c6HealthUptimeS })
    });
  }
  // `/entry/identity` is NOT answered here: it is a real HTTP request to this gate's server
  // (see the server's own branch), so the page's boot read is measured over the wire instead of
  // a Playwright stub. The console genuinely has no `/entry/*` route, and 2.0.50 broke because
  // the page fallback answered that read with a page-shaped 303 instead of an honest 404.
  // THE DEVICE-LOCAL BOOTSTRAP PROBE (S3.5). The page asks for its panel token at the canonical
  // root as well as the device's legacy mount, and a console-served page has no such route: 404
  // is this origin's honest answer, and the console error it logs is excused below by URL. A 200
  // here would make the gate's page believe a device had served it.
  if (method === 'GET' && pathname === '/api/panel/bootstrap') {
    return json({ error: 'not_found' }, 404);
  }
  if (method === 'POST' && pathname === '/enroll' && state.failEnroll) {
    return json({ error: 'enrollment_unavailable' }, 500);
  }
  if (method === 'GET' && pathname === '/fleet') {
    const held = state.fleetDelayMs
      ? { delayMs: state.fleetDelayMs }
      : {};
    if (state.failFleet) return { ...json({ error: 'console_unavailable' }, 500), ...held };
    // A FLEET OF ZERO IS A STATE THE GATE MUST BE ABLE TO DRAW (the fortieth list). It is the page
    // a new operator meets, and it had no leg at all — which is why the installer could be the
    // page's smallest, last block for two lists without a test noticing.
    if (state.emptyFleet) return { ...json([]), ...held };
    return { ...json([DEVICE, OFFLINE_DEVICE, QUIET_DEVICE, BIG_DEVICE, ...a3Fixture.extraFleet]), ...held };
  }
  // THE INSTALLER READ. One answer per fleet render; the page must not poll it, and the gate
  // counts the requests so a poll would show up here.
  if (method === 'GET' && pathname === '/installer') {
    state.installerRequests += 1;
    return json(state.installerAvailable ? INSTALLER : { available: false });
  }
  if (method === 'GET' && /^\/fleet\/[^/]+\/tools$/.test(pathname)) {
    // D1/O21: `/fleet/:id/tools` is retired; the page's catalogue is `GET /tools` plus the embedded
    // fallback. A request here is a failure, counted so the end of the gate names it.
    state.fleetToolsRequests += 1;
    return json({ error: 'not_found' }, 404);
  }
  if (method === 'GET' && /^\/fleet\/[^/]+\/connections$/.test(pathname)) return json([]);
  // The workspace's trust profile: one read any member makes, two admin writes. The page opens
  // this read on the Access page, so an unanswered route is an unhandled fixture request.
  if (method === 'GET' && pathname === '/workspace') return json(workspaceFixture());
  if (method === 'POST' && pathname === '/workspace/policy') {
    const draft = bodyOf(request);
    if (draft.policy !== 'open' && draft.policy !== 'strict') return json({ error: 'invalid_policy' }, 400);
    state.workspacePolicy = draft.policy;
    return json(workspaceFixture());
  }
  if (method === 'POST' && pathname === '/workspace/grants') {
    const draft = bodyOf(request);
    if (typeof draft.device_id !== 'string' || !/^[a-f0-9]{64}$/.test(draft.device_id)) {
      return json({ error: 'invalid_device_id' }, 400);
    }
    if (!state.workspaceGrants.includes(draft.device_id)) state.workspaceGrants.push(draft.device_id);
    return json(workspaceFixture());
  }
  if (method === 'GET' && pathname === '/tokens') return json([...TOKENS, ...a3Fixture.tokens]);
  if (method === 'POST' && pathname === '/tokens') {
    const draft = bodyOf(request);
    const deviceScope = Object.hasOwn(draft, 'device_id'), fleetScope = Object.hasOwn(draft, 'device_ids');
    if (deviceScope && fleetScope) return json({ error: 'ambiguous_scope' }, 400);
    const validScope = deviceScope ? typeof draft.device_id === 'string' && /^[a-f0-9]{64}$/.test(draft.device_id)
      : fleetScope && Array.isArray(draft.device_ids) && draft.device_ids.length > 0 && draft.device_ids.every((id) => typeof id === 'string' && /^[a-f0-9]{64}$/.test(id));
    if (!validScope || typeof draft.name !== 'string' || !draft.name.trim() || !Array.isArray(draft.tools) || !draft.tools.length || draft.tools.some((tool) => !TOOL_NAMES.includes(tool)) || typeof draft.allow_destructive !== 'boolean') return json({ error: 'invalid_token_draft' }, 400);
    const metadata = { id: `a3-fixture-token-${a3Fixture.tokens.length + 1}`, name: draft.name.trim(),
      kind: draft.device_ids ? 'fleet' : 'device', device_id: draft.device_id ?? '', ...(draft.device_ids ? { device_ids: draft.device_ids } : {}),
      tools: [...draft.tools], allow_destructive: draft.allow_destructive, created_at_ms: NOW,
      ...(draft.expires_in_s ? { expires_at_ms: NOW + draft.expires_in_s * 1000 } : {}) };
    a3Fixture.lastMint = structuredClone(draft);
    a3Fixture.tokens.push(metadata); // Registry responses contain metadata only, never the one-time value.
    return json({ ...metadata, token: `srm_a3_ui_fixture_${a3Fixture.tokens.length}_never_live` });
  }
  // Newest first, as the console serves it: the console's own read is the newer row. `?device=`
  // narrows during the read, exactly as the console does; the gate's one machine owns both rows.
  // **THE RANGE AS A FILE.** The page's Export fetches this route with the bounds the Time
  // control drew; the gate answers chronological JSON Lines and records the query, so the leg
  // below proves the button asked for the range rather than saving whatever happened to be drawn.
  if (method === 'GET' && pathname === '/audit/export') {
    if (state.refuseExport) {
      state.exportRequests += 1;
      return json({ error: 'the range holds more lines than the console will scan' }, 413);
    }
    const fromMs = Number(url.searchParams.get('from'));
    const toMs = Number(url.searchParams.get('to'));
    const device = url.searchParams.get('device');
    const source =
      device === BIG_DEVICE.id ? BIG_WINDOW_LINES : [CONSOLE_LINE, AUDIT_LINE, ...HISTORIC_LINES];
    const lines = source
      .filter((line) => device === null || line.device_id === device)
      .filter((line) => line.ts_ms >= fromMs && line.ts_ms < toMs)
      .sort((left, right) => left.ts_ms - right.ts_ms);
    state.exportRequests += 1;
    state.lastExport = { from: fromMs, to: toMs, device, count: lines.length };
    const compact = (ms) => new Date(ms).toISOString().replace(/[-:]/g, '');
    const filename = `summrise-audit-${compact(fromMs)}_to_${compact(toMs)}.ndjson`;
    return ndjson(lines.map((line) => JSON.stringify(line)).join('\n') + (lines.length ? '\n' : ''), {
      'content-type': 'application/x-ndjson',
      'content-disposition': `attachment; filename="${filename}"`,
      'x-audit-range': `from=${fromMs}; to=${toMs}`
    });
  }
  if (method === 'GET' && pathname === '/audit') {
    const device = url.searchParams.get('device');
    // **THE END LEG'S WINDOW IS A MACHINE'S OWN 1000 LINES.** The measured shape needs a full answer
    // under a sentence that claims only the rows the controls reach; the other machines keep the
    // small day the earlier legs assert on.
    const source =
      device === BIG_DEVICE.id ? BIG_WINDOW_LINES : [CONSOLE_LINE, AUDIT_LINE, ...HISTORIC_LINES];
    const scoped = source.filter((line) => device === null || line.device_id === device);
    // **A RANGE IS THE TABLE'S REQUEST.** The Time control sends `from`/`to`; the gate serves the
    // same `[from, to)` rule the console does and records the request the page made, so the leg
    // below proves a preset fired it rather than filtering a window in the browser.
    const from = url.searchParams.get('from');
    const to = url.searchParams.get('to');
    if (from !== null || to !== null) {
      const fromMs = Number(from);
      const toMs = Number(to);
      const lines = scoped
        .filter((line) => line.ts_ms >= fromMs && line.ts_ms < toMs)
        .sort((left, right) => right.ts_ms - left.ts_ms);
      state.rangeRequests += 1;
      state.lastRange = { from: fromMs, to: toMs, count: lines.length };
      return json({ lines, lines_read: scoped.length, at_limit: false });
    }
    // Newest first, as the console serves it.
    return json(scoped.sort((left, right) => right.ts_ms - left.ts_ms));
  }
  // **THE FILE THE WINDOW IS READ FROM.** The page states this beside its cap sentence; the gate
  // serves the measured shape (an 8.4 MiB current file and one older generation) so the line it
  // asserts is the sentence the console would produce, not a fixture with no rotation.
  if (method === 'GET' && pathname === '/audit/source') {
    return json({
      file: 'audit.jsonl',
      bytes: 8_808_038,
      oldest_ts_ms: DAY_START.getTime() + 1_000,
      newest_ts_ms: NOW,
      max_bytes: 8_388_608,
      rotations: 1,
      rotated: {
        file: 'audit.1.jsonl',
        oldest_ts_ms: DAY_START.getTime() - 6 * 60 * 60_000
      }
    });
  }
  // The day, not the window: Activity's header counts this; the window sentence keeps its own rows.
  if (method === 'GET' && pathname === '/audit/day') {
    const device = url.searchParams.get('device');
    const source = device === BIG_DEVICE.id ? BIG_UNIQUE : TODAY_LINES;
    // **THE DAY NAMES ITS MIDNIGHT (the forty-fourth list).** The real console publishes
    // `day_start_ms` so the page's labels cut where the count cut; a stub that omitted it would let
    // the page fall back to the browser's day and the gate would never see the difference.
    return json({
      ...dayCounts(source.filter((line) => device === null || line.device_id === device)),
      day_start_ms: DAY_START.getTime()
    });
  }
  // **THE FLEET'S RECORD (round 13).** Activity fans out to every online machine it draws for that
  // machine's newest journal page and its day. The gate's machines are fixtures with no journal,
  // which is a fact the page draws silently; answering 404 instead would leave the page's failure
  // sentence as the only thing this harness could assert, and the browser's console error would fail
  // the run. So both routes answer the device's own "no journal" shape.
  if (method === 'GET' && pathname === '/journal/read') {
    const device = url.searchParams.get('device');
    return json({
      device,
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
    const device = url.searchParams.get('device');
    const from = Number(url.searchParams.get('from') ?? 0);
    const to = Number(url.searchParams.get('to') ?? 0);
    return json({
      device,
      journal: false,
      day_start_ms: from,
      day_end_ms: to,
      oldest_seq: 0,
      last_seq: 0,
      scanned: 0,
      more: false,
      calls: {
        console: { calls: 0, failed: 0 },
        panel: { calls: 0, failed: 0 },
        mesh: { calls: 0, failed: 0 },
        loopback: { calls: 0, failed: 0 },
        unknown: { calls: 0, failed: 0 }
      },
      read_at_ms: NOW,
      unknown: false
    });
  }
  if (method === 'GET' && pathname === '/denials') return json([]);
  // The console's static registry: the page's one catalogue (D1/O21), with each tool's destructive
  // flag and description. Every form counts this read; no machine is selected or read for it.
  if (method === 'GET' && pathname === '/tools')
    return json(
      TOOL_NAMES.map((name) => ({
        name,
        description: `${name} on the gate machine`,
        destructive: DESTRUCTIVE_TOOLS.has(name)
      }))
    );

  if (method === 'POST' && pathname === '/mcp') {
    const call = bodyOf(request)?.request?.params;
    const name = call?.name;
    const args = call?.arguments ?? {};
    // **THE DEVICE'S TXN GATE, MIRRORED.** Required no-session calls must carry the page's working
    // transaction; a missing `txn` fails like a real target's `session_required`, not silently.
    if (REQUIRED_NO_SESSION.has(name) && !work.txns.has(String(args.txn ?? ''))) {
      return json({ result: { isError: true, content: [{ type: 'text', text: SESSION_REQUIRED(name) }] } });
    }
    if (name === 'terminal.list') {
      // The page's hidden work sessions are listed too, as a real device lists them; the page's
      // own filter is what must keep them out of the UI.
      const sessions = [...work.sessions].map(([id, entry]) => ({
        id,
        kind: 'pty',
        started_at_ms: NOW,
        holder: { kind: 'mesh', token_id: null },
        goal: { text: entry.goal, by: { kind: 'mesh', token_id: null }, at_ms: NOW }
      }));
      if (sessions.length > 0) work.listed += 1;
      if (state.created >= 3) sessions.push({ id: 'gate-pty-3', kind: 'pty', started_at_ms: NOW,
        holder: { kind: 'console', token_id: null }, goal: { text: LONG_UNICODE, by: { kind: 'console', token_id: null }, at_ms: NOW } });
      return json({ result: { content: [{ type: 'text', text: JSON.stringify(sessions) }] } });
    }
    if (name === 'terminal.screen') {
      state.screenReads += 1;
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ lines: [args.id === 'gate-pty-3' ? 'Fixture terminal / 终端夹具' : args.id === RETAINED_SESSION ? RETAINED_TEXT.trim() : MARKER] }) }] } });
    }
    // **THE MACHINE TAB'S PROCESS TABLE NEEDS A LIST TO DRAW.** The fixture answered nothing for
    // `system.process_list`, so the gate's Machine page had no table and the leg that measures its
    // action column had nothing to measure. This is the operator's own shape: four rows the device
    // will not end (pid 0/4 and two kernel names) and four it would, one of them a reused-name
    // worker that must still be identified by pid.
    if (name === 'system.process_list') {
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify([
                { pid: 0, name: '[System Process]', memory_kb: 0 },
                { pid: 4, name: 'System', memory_kb: 0 },
                { pid: 224, name: 'Registry', memory_kb: 0 },
                { pid: 692, name: 'smss.exe', memory_kb: 0 },
                { pid: 828, name: 'LogonUI.exe', memory_kb: 74_496 },
                { pid: 1140, name: 'VirtualBoxVM.exe', memory_kb: 921 },
                { pid: 4242, name: 'nginx.exe', memory_kb: 82_000 },
                { pid: 9001, name: 'summrise-console.exe', memory_kb: 12_288 }
              ])
            }
          ]
        }
      });
    }
    // **THE DEEP-LINK LEG'S BROWSER PAYLOAD IS THE PAGE'S OWN, NOT THE LINK'S.** The Browser view
    // lists a page when it mounts; the tray's link only fills the address field. `browser.open` is
    // counted so the leg can assert the link never pressed it.
    if (name === 'browser.list') {
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify([
                { id: 'gate-browser-page', title: 'Example', url: 'https://example.test/a', type: 'page' }
              ])
            }
          ]
        }
      });
    }
    if (name === 'browser.open') {
      state.browserOpens += 1;
      return json({
        result: {
          content: [{ type: 'text', text: JSON.stringify({ target: 'gate-browser-page' }) }]
        }
      });
    }
    if (name === 'terminal.create') {
      // Only the page's umbrella passes a goal; the operator's New session does not. The hidden
      // session has its own id sequence and never changes `state.created`.
      if (typeof args.goal === 'string' && args.goal.length > 0) {
        work.seq += 1;
        const id = `gate-work-${work.seq}`;
        work.sessions.set(id, { txn: null, goal: args.goal });
        return json({ result: { content: [{ type: 'text', text: JSON.stringify({ id }) }] } });
      }
      state.opened = true;
      state.created += 1;
      return json({
        result: { content: [{ type: 'text', text: JSON.stringify({ id: `gate-pty-${state.created}` }) }] }
      });
    }
    // The page's terminal work rides the session's transaction: it begins one after
    // `terminal.create`, and `terminal.close` ends that transaction with the session. The page's
    // hidden work session also begins its umbrella here; the device's own tests own the policy.
    if (name === 'txn.begin') {
      const session = String(args.session ?? '');
      const hidden = work.sessions.get(session);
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
        const txn = `gate-work-txn-${session.slice('gate-work-'.length)}`;
        hidden.txn = txn;
        work.txns.set(txn, session);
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
                txn: `gate-txn-${state.created}`,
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
      const data = String(args.data ?? '');
      state.writes += data;
      if (state.writes.includes(MARKER)) state.echoed = true;
      state.writeCalls += 1;
      // **THE CONSOLE PUBLISHES ONE ACTIVITY LINE PER WRITE.** Its `terminal.write` evidence is the
      // session and the input; the page's session card reads exactly that. Without it the card has
      // no last input, so the card's line is a fact of the live stream, not of the MCP answer.
      const publish = (ts_ms) => {
        pushEvent('activity', {
          ts_ms,
          kind: 'mcp',
          device_id: DEVICE.id,
          status: 200,
          tool: 'terminal.write',
          caller: 'console',
          live: true,
          sentence: 'Typed into a terminal',
          evidence: { session: String(args.id ?? ''), input: data }
        });
      };
      // **HOLD THE FIRST REPLY SO THE PAGE'S OWN BATCHER SPLITS THE LINE.** The first chunk goes out
      // at once and the rest wait behind it; the measured 84T split `echo audit37-terminal` into two
      // writes 923 ms apart. The card must join them, not draw the newest batch (the measured
      // `cho audit37-terminal`). The hold is released by the leg once the whole marker is typed, so
      // the split does not race the host's typing speed. A run that sent one write cannot prove the
      // join, so the leg below refuses it.
      const answer = { result: { content: [{ type: 'text', text: '{}' }] } };
      if (state.writeCalls === 1) {
        return {
          ...json(answer),
          holdFor: heldWrite,
          // The console publishes a call's row when the call completes; releasing the held answer
          // is that moment, and the burst's rows are stamped from it (see `writeBurstAt`).
          atRelease: () => {
            writeBurstAt = Date.now();
            publish(writeBurstAt);
          }
        };
      }
      publish(writeBurstAt === null ? Date.now() : writeBurstAt + 1);
      return json(answer);
    }
    if (name === 'terminal.read') {
      if (args.id === 'gate-pty-3') {
        return json({ result: { content: [{ type: 'text', text: JSON.stringify({ data: '', cursor: state.visualCursor ?? 0 }) }] } });
      }
      // **THE PAGED CATCH-UP.** The second pty's ring no longer holds the page's cursor, so its
      // recovery must page the retained output through `terminal.read` with `limit`, draw it, and
      // subscribe again only at the cursor the page reached. One short page is the ring's end.
      if (args.id === RETAINED_SESSION && typeof args.limit === 'number') {
        state.limitedReads += 1;
        const cursor = Number(args.cursor);
        if (state.limitedFrom === null) state.limitedFrom = cursor;
        if (cursor === RETAINED_FROM) {
          return json({
            result: {
              content: [
                {
                  type: 'text',
                  text: JSON.stringify({ data: RETAINED_TEXT, cursor: RETAINED_END })
                }
              ]
            }
          });
        }
        return json({
          result: { content: [{ type: 'text', text: JSON.stringify({ data: '', cursor }) }] }
        });
      }
      // THE ECHO. The marker the page typed is what comes back on the next read; this is not a
      // shell and the script says so in its PASS line.
      if (state.echoed && state.cursor === 0) {
        state.cursor = MARKER.length + 2;
        return json({
          result: { content: [{ type: 'text', text: JSON.stringify({ data: MARKER + '\r\n', cursor: state.cursor }) }] }
        });
      }
      return json({
        result: { content: [{ type: 'text', text: JSON.stringify({ data: '', cursor: state.cursor }) }] }
      });
    }
    if (name === 'memory.list' || name === 'memory.search') {
      if (state.memoryRefused) return json({ result: { content: [{ type: 'text', text: JSON.stringify({ ok: false, error: 'The fixture refused this memory read.' }) }] } });
      const rows = name === 'memory.search' && !LONG_UNICODE.includes(String(args.query)) ? [] : MEMORY;
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ ok: true, results: rows }) }] } });
    }
    if (name === 'monitor.list') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ ok: true, interval_secs: 15, targets: [WATCH] }) }] } });
    }
    if (name === 'forward.list') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify(FORWARDS) }] } });
    }
    if (name === 'files.read') {
      return json({ result: { content: [{ type: 'text', text: LONG_UNICODE + '\n' }] } });
    }
    if (name === 'screen.capture') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ data: ICON_PNG.toString('base64'), width: 1, height: 1 }) }] } });
    }
    if (name === 'browser.screenshot') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ data: ICON_PNG.toString('base64'), bytes: ICON_PNG.length }) }] } });
    }
    if (name === 'files.list') {
      // A root with a folder, a file and a name the filter can narrow. The Files leg measures the
      // filter's place at 390, so the listing must be non-empty (the control is drawn with it).
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify([
                { name: 'docs', kind: 'directory', len: 0 },
                { name: 'audit.jsonl', kind: 'file', len: 2048 },
                { name: 'notes.txt', kind: 'file', len: Buffer.byteLength(LONG_UNICODE + '\n') }
              ])
            }
          ]
        }
      });
    }
    if (name === 'plugins.logs') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ lines: [LONG_UNICODE] }) }] } });
    }
    if (name === 'plugins.list') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify([PLUGIN]) }] } });
    }
    if (name === 'runs.list') {
      return json({
        result: { content: [{ type: 'text', text: JSON.stringify([LONG_RUN, RUN]) }] }
      });
    }
    // RECOVERY FIXTURE (Task 9): the bounded answer to one "Check status" press on an uncertain
    // run. The device asserts `unknown` and copies no exit, no command, no path and no output body;
    // `readRunStatus` must render it as the neutral "The result is not confirmed" and never a
    // success or a fabricated exit. This is the honest status-check branch of the runs.exec case
    // pushed on the Overview leg below.
    if (name === 'runs.status') {
      statusReads += 1;
      return json({
        result: {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                id: args.id,
                state: 'unknown',
                exit_code: null,
                output: '',
                cursor: 0,
                next_cursor: null,
                truncated: false,
                pruned: false,
                history_recorded: false
              })
            }
          ]
        }
      });
    }
    if (name === 'runs.get') {
      // The record the id names. The audit's long row is a record of its own, so the gate can open
      // it and measure what the record paints, not the short row the Activity link opened.
      const record = args.id === LONG_RUN.id ? LONG_RUN : RUN;
      return json({ result: { content: [{ type: 'text', text: JSON.stringify(record) }] } });
    }
    if (name === 'terminal.close') {
      const id = String(args.id ?? '');
      const hidden = work.sessions.get(id);
      if (hidden) {
        work.sessions.delete(id);
        if (hidden.txn) work.txns.delete(hidden.txn);
        return json({ result: { content: [{ type: 'text', text: JSON.stringify({ closed: true, txn_aborted: hidden.txn }) }] } });
      }
      return json({ result: { content: [{ type: 'text', text: '{}' }] } });
    }
    if (name === 'txn.commit' || name === 'txn.abort') {
      const txn = String(args.txn ?? '');
      work.txns.delete(txn);
      for (const entry of work.sessions.values()) if (entry.txn === txn) entry.txn = null;
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({ txn, state: name === 'txn.commit' ? 'committed' : 'aborted' }) }] } });
    }
    if (name === 'state.get') {
      return json({ result: { content: [{ type: 'text', text: JSON.stringify({
        health: { status: 'ok', version: DEVICE.version, pid: 42421, poisoned: false }, state: {},
        events: [{ id: 1, event: 'fixture.state.read', tool: 'state.get', decision: 'allow', ok: true, transport: 'console', ts_ms: NOW }]
      }) }] } });
    }
    unhandledRequests.push(`MCP ${name}`);
    return json({ error: { code: -32601, message: `browser-gate has no ${name}` } }, 200);
  }
  unhandledRequests.push(`${method} ${pathname}`);
  return json({ error: 'not_found' }, 404);
}

await mkdir(OUT); // A supplied artifact directory must be fresh; never overwrite a prior run.
await writeFile(path.join(OUT, 'inputs.json'), JSON.stringify(inputs, null, 2) + '\n');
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
  // **THE ENTRY IDENTITY READ IS A REAL HTTP REQUEST, NOT A PLAYWRIGHT STUB** (C3-7; P0 2.0.50).
  // The page fetches `/entry/identity?nonce=<32 hex>` during boot and reads exactly 404 as
  // `not-entry-origin` (entryIdentity.ts). The console has no `/entry/*` route — that namespace
  // belongs to the device entry door — so 404 is its honest answer. Answering it over the wire
  // is what lets the boot leg assert the status the browser actually received: the 2.0.50 break
  // was the console's page fallback answering 303 to `/#entry/identity`, which the browser
  // followed to 200 HTML and the page then read as `entry_identity_invalid`, replacing the whole
  // App (sign-in included) with the identity warning. The Rust router's side of the same
  // contract is `routes_doc::the_entry_namespace_is_never_a_page_destination`; this gate can
  // only see its own server, so the Rust test is the one that catches a console regression.
  if (request.method === 'GET' && url.pathname === '/entry/identity') {
    response.writeHead(404, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store' });
    response.end(JSON.stringify({ error: 'not_found' }));
    return;
  }
  // THE STREAM IS ANSWERED BY THIS SERVER, NOT BY Playwright's route stub: a stub response is one
  // complete body, and a stream that ends immediately is the failure this gate must not disguise.
  // The echo is written the moment `terminal.write` saw the marker, which is what the page reads
  // back through xterm.
  if (request.method === 'GET' && streamRoute.test(url.pathname)) {
    state.streamOpened = true;
    const session = url.pathname.split('/')[3];
    const from = Number(url.searchParams.get('from') ?? '0');
    response.writeHead(200, {
      'content-type': 'text/event-stream; charset=utf-8',
      'cache-control': 'no-store',
      'x-accel-buffering': 'no'
    });
    response.write(': stream open\n\n');
    // **A CURSOR TOO OLD IS REFUSED HERE, AND ONLY HERE.** The page must page the retained bytes
    // through the MCP read above and open a NEW connection at the cursor that page reached; a page
    // that only moves its map never draws the retained bytes below.
    if (session === RETAINED_SESSION) {
      if (from < RETAINED_FROM) {
        state.oldCursorRefusals += 1;
        response.write(
          `event: fault\ndata: ${JSON.stringify({
            sentence: `terminal.read: the cursor ${from} is older than the retained output, which starts at ${RETAINED_FROM}`,
            status: 200
          })}\n\n`
        );
      } else {
        // The retained bytes arrived on the limited read. This connection is the page's resume at
        // the cursor that page reached, so it carries no output of its own; a later reconnect after
        // real output would move the fact, but the gate sends none.
        if (state.retainedFrom === null) state.retainedFrom = from;
      }
    }
    if (session === 'gate-pty-3') {
      const data = 'Fixture terminal / 终端夹具\r\n';
      state.visualCursor = Buffer.byteLength(data);
      response.write(`event: output\ndata: ${JSON.stringify({ data, cursor: state.visualCursor })}\n\n`);
    }
    const timer = setInterval(() => {
      if (session !== RETAINED_SESSION && state.echoed && !state.streamEchoed) {
        state.streamEchoed = true;
        response.write(
          `event: output\ndata: ${JSON.stringify({ data: MARKER + '\r\n', cursor: MARKER.length + 2 })}\n\n`
        );
        return;
      }
      response.write(': ping\n\n');
    }, 25);
    request.on('close', () => clearInterval(timer));
    return;
  }
  // THE ACTIVITY STREAM, ANSWERED THE SAME WAY. The page follows /events for its newest lines; a
  // 404 there is a console error and the gate fails on it at the end. One snapshot is enough, and
  // the stream stays open so EventSource does not reconnect in a loop.
  if (request.method === 'GET' && url.pathname === '/events') {
    response.writeHead(200, {
      'content-type': 'text/event-stream; charset=utf-8',
      'cache-control': 'no-store',
      'x-accel-buffering': 'no'
    });
    // Oldest first, as the console serves a snapshot.
    response.write(
      `event: snapshot\ndata: ${JSON.stringify({ lines: [AUDIT_LINE, CONSOLE_LINE], running: [] })}\n\n`
    );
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
console.log(`browser-gate: page at ${base} (echo MCP, not a shell)`);

// **PLAYWRIGHT'S SHARED-MEMORY DEFAULT IS WRONG ON A LOADED HOST.** `--disable-dev-shm-usage` sends
// Chrome's shared memory to /tmp on the same IO-starved disk, and the launch then times out before
// the browser ever answers. /dev/shm is 5.9 GiB here, so keep Chrome's own default and give a loaded
// machine minutes, not Playwright's 30 s default, to publish its port.
// hasTouch makes the page a touch device: `(pointer: coarse)` is then true, which is the medium
// the touch-target rules and the census are written for. A desktop narrowed to 390 is not a phone.
const context = await chromium.launchPersistentContext(path.join(OUT, 'profile'), { executablePath: EXECUTABLE, headless: true, hasTouch: true, colorScheme: 'light', forcedColors: 'none', reducedMotion: 'no-preference', viewport: { width: 1280, height: 900 }, ignoreDefaultArgs: ['--disable-dev-shm-usage'], timeout: 600_000 }).catch((error) => { server.close(); throw error; });
const page = context.pages()[0];
// R3/R5: waits written without an explicit `timeout`, and every navigation, rely on Playwright's
// 30 s defaults. Routing the defaults through the same budget makes WAIT_SCALE cover them too;
// at WAIT_SCALE=1 these are exactly Playwright's own 30 000 ms defaults (CI unchanged).
page.setDefaultTimeout(waitBudget(30_000));
page.setDefaultNavigationTimeout(waitBudget(30_000));
// r48 AX pilot: lazy client; no CDP session exists unless CONSOLE_GATE_AX=1 and a leg snapshots.
const ax = AX_ENABLED ? createAxClient(page, OUT, EXECUTABLE) : null;
// **AND THE BROWSER AGREES WITH THE FIXTURE.** `NOW` is pinned; the page's clock is pinned to the SAME
// instant, so the labels it draws ("2m ago", "Today") and the windows it asks for are computed from the
// time the fixture was built at. Without this the gate would reason about noon and the page about 00:09 —
// the same mismatch, one layer down.
await page.clock.setFixedTime(NOW);
console.log(`browser-gate: the fixture's clock is ${new Date(NOW).toISOString()}`);
const errors = [];
page.on('console', (message) => {
  if (message.type() !== 'error') return;
  // The gate deliberately answers one export with a 413; the browser logs the refused fetch as a
  // resource error, and that refusal is the state under test, not a page fault.
  if (state.refuseExport && message.text().includes('413')) return;
  // And for the deliberately refused sign-in: the browser logs `/auth`'s 401 as a resource error,
  // while the panel's alert is what that leg measures.
  if (state.refuseSignIn && message.text().includes('401')) {
    // R4: the sign-in leg waits for this flag instead of sleeping 300 ms for the line to arrive.
    state.refusedSignInLogged = true;
    return;
  }
  // The last two legs answer `/fleet` and `/enroll` with 500 on purpose: the failure state is
  // what they measure, not a page fault.
  if ((state.failFleet || state.failEnroll) && message.text().includes('500')) return;
  // The boot-time `/entry/identity` read (C3-7) and the device-local bootstrap probe (S3.5) are
  // answered 404 by this fixture, which is the loopback console's honest no-such-route answer; the
  // browser logs each as a resource error on every page load. Excused by URL so no other 404 is
  // let through.
  if (
    message.text().includes('404') &&
    ['/entry/identity', '/api/panel/bootstrap'].some((path) =>
      (message.location()?.url ?? '').includes(path)
    )
  ) return;
  errors.push(message.text());
});
page.on('pageerror', (error) => errors.push('pageerror: ' + error.message));
page.on('response', (response) => {
  if (response.status() >= 400) console.error('browser-gate: HTTP', response.status(), response.url());
});

await page.route('**/*', async (route) => {
  const url = new URL(route.request().url());
  if (url.origin !== base) return route.continue();
  if (url.pathname === '/' || url.pathname === '/index.html' || ICONS.has(url.pathname)) return route.continue();
  if (url.pathname === '/events') return route.continue();
  // The entry identity read is the server's honest 404, not a stubbed JSON body (see its branch).
  if (url.pathname === '/entry/identity') return route.continue();
  if (streamRoute.test(url.pathname)) return route.continue();
  const reply = apiReply(route.request(), url);
  // A held reply is how the page's own write batcher is made to split one typed line (see the
  // `terminal.write` branch): the hold is a gate handshake, not a timer, and the row is published
  // when it is released, as the console publishes a call's row on completion.
  if (reply.holdFor) await reply.holdFor;
  if (reply.atRelease) reply.atRelease();
  if (reply.delayMs) await new Promise((resolve) => setTimeout(resolve, reply.delayMs));
  const headers = { 'cache-control': 'no-store' };
  if (reply.status === 204) return route.fulfill({ status: 204, headers });
  return route.fulfill({
    status: reply.status,
    headers: {
      ...headers,
      'content-type': 'application/json; charset=utf-8',
      ...(reply.headers ?? {})
    },
    body: reply.raw ?? JSON.stringify(reply.body)
  });
});

const steps = [];
function step(name) {
  steps.push(name);
  console.log(`browser-gate: ${name}`);
}

/**
 * R4: poll a Node-side condition until it holds, on a budget that scales with the host like every
 * other wait. Returns true when it held and false when the budget ran out; the assertion that
 * follows still decides whether the state is right, so waiting never turns a failure into a pass.
 */
async function waitForCondition(check, { timeout = 10_000, interval = 50 } = {}) {
  const deadline = Date.now() + waitBudget(timeout);
  for (;;) {
    try {
      if (await check()) return true;
    } catch {
      /* a read during a re-render is retried until the budget runs out */
    }
    const remaining = deadline - Date.now();
    if (remaining <= 0) return false;
    await page.waitForTimeout(Math.min(interval, remaining));
  }
}

/**
 * R4: wait for the finite animations/transitions inside `root` (the whole document when omitted) to
 * finish, so a geometry read or a screenshot sees the settled layout instead of a frame of the
 * sheet's 180 ms entrance. Infinite decorative animations (the live-dot pulse) are ignored. The
 * budget scales with the host; if it runs out the caller's assertion still owns the verdict.
 */
async function waitForAnimationsSettled({ root = null, timeout = 5_000 } = {}) {
  try {
    await page.waitForFunction(
      (selector) => {
        const scope = selector ? document.querySelector(selector) : document;
        if (!scope) return true;
        return !document.getAnimations().some((animation) => {
          if (animation.playState !== 'running') return false;
          const timing = animation.effect?.getTiming?.();
          if (timing && timing.iterations === Infinity) return false;
          const target = animation.effect?.target;
          return !target || scope === document || scope.contains(target);
        });
      },
      root,
      { timeout: waitBudget(timeout) }
    );
  } catch {
    /* the caller's assertion still owns the verdict */
  }
}

/**
 * Make the page look at the fleet again after this script changed the fixture, and wait until it
 * actually did: the fleet read is event-driven (a channel boundary, or the tab coming back), with
 * one minute-long fallback, so a leg that needs the new answer without a reload asks for it the
 * way the operator does - the window's focus event - instead of waiting out the fallback.
 */
const rereadFleet = async () => {
  const before = countOf('/fleet');
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  if (!(await waitForCondition(() => countOf('/fleet') > before, { timeout: 10_000 }))) {
    throw new Error('the page did not reread /fleet after the focus event');
  }
  await page.waitForTimeout(waitBudget(150));
};

// A3 keeps four global destinations and a separate selected-machine workspace.
async function clickWorkspace(label) {
  const nav = page.getByRole('navigation', { name: 'Destinations', exact: true });
  if (!await nav.isVisible()) await page.getByRole('button', { name: 'Navigation', exact: true }).click();
  await nav.getByRole('button', { name: label, exact: true }).click();
  const toggle = page.getByRole('button', { name: 'Navigation', exact: true });
  if (await toggle.count()) await page.waitForFunction(() => document.querySelector('.workspace-nav-toggle')?.getAttribute('aria-expanded') === 'false', null, { timeout: waitBudget(10_000) });
}
async function assertReadableControls(selector, label) {
  const result = await page.locator(selector).first().evaluate((root) => {
    const visible = (node) => node.getClientRects().length > 0 && node.checkVisibility({ checkVisibilityCSS: true, checkOpacity: true }) && !node.closest('[hidden], [aria-hidden="true"]');
    const box = root.getBoundingClientRect(), minimum = innerWidth < 640 ? 40 : 32;
    const controls = [...root.querySelectorAll('button, summary, input, select, textarea, a.btn')].filter(visible);
    const bad = controls.flatMap((node) => {
      const target = node.matches('input[type="checkbox"], input[type="radio"]') ? node.closest('label') ?? node : node;
      const rect = target.getBoundingClientRect();
      return rect.height + .01 < minimum || rect.left < box.left - 1 || rect.right > box.right + 1
        ? [{ name: (node.getAttribute('aria-label') || node.textContent || node.tagName).trim().slice(0, 60), height: rect.height, left: rect.left, right: rect.right }] : [];
    });
    return { controls: controls.length, bad, withinViewport: box.left >= -1 && box.right <= innerWidth + 1, width: box.width };
  });
  if (!result.controls || !result.withinViewport || result.bad.length) throw new Error(`${label}: unreachable or undersized controls in the actual A3 work plane ${JSON.stringify(result)}`);
}
// Touch-target census (touch-target spec §6.2), strict. It measures the rendered DOM of one
// surface on BOTH axes with a coarse pointer, and every visible, enabled interactive element must
// clear 44x44. The only way under that floor is TOUCH_EXCEPTIONS below -- explicit, reasoned,
// enforced at WCAG 2.5.8's 24px floor with the 8px neighbour gap checked, and printed in the log.
// Inline prose links are exempt and counted (2.5.8's inline exception); a disabled control is not
// a target (its inactive exception) and is counted as inactive. Named `strict` selectors are
// regression pins: each must be measured at least once and must clear its floor. An empty page is
// never coverage: a surface that measures nothing throws.
const TOUCH_CANDIDATES = 'button, summary, input:not([type="hidden"]), select, textarea, a[href], [role="tab"], [role="button"], [role="menuitem"], [role="link"]';
// The exception list is the only door under 44. Each entry says why the target cannot grow: a
// secondary action inside a dense data table keeps the row readable, and a row link or breadcrumb
// is navigation inside dense text. They are still measured at 24 with the gap rule -- an exception
// is a lower floor, not a skip. Tightening this list is tracked follow-up: every entry is a
// target that would rather be 44.
const TOUCH_EXCEPTIONS = [
  { selector: '.audit-disclosure', reason: 'audit row disclosure: secondary action in a dense table' },
  { selector: '.audit-more', reason: 'audit "more": secondary action in a dense table' },
  { selector: '.token-disclosure', reason: 'token row disclosure: secondary action in a dense table' },
  { selector: '.runs-open', reason: 'runs row open: secondary action in a dense list' },
  { selector: '.memory-open', reason: 'memory row open: secondary action in a dense list' },
  { selector: '.files-name', reason: 'file row name: row link in a dense file table' },
  { selector: '.files-crumb', reason: 'file breadcrumb: inline navigation in a dense header' },
  { selector: '.timeline-more', reason: 'activity timeline "more": secondary action in a dense stream' },
  { selector: '.card-details > summary', reason: 'card details disclosure: secondary action inside a card' }
];
// Target failures are collected and thrown once at the end, so one run reports every surface
// instead of stopping at the first one.
const touchFailures = [];
async function assertTouchTargets(rootSelector, label, opts = {}) {
  const settings = { floor: 44, exceptionFloor: 24, exceptions: TOUCH_EXCEPTIONS, strict: [], candidates: TOUCH_CANDIDATES, ...opts };
  if (!await page.evaluate(() => window.matchMedia('(pointer: coarse)').matches)) {
    throw new Error(`${label}: the pointer is not coarse, so the touch rules are not in force (the context needs hasTouch)`);
  }
  const result = await page.locator(rootSelector).first().evaluate((root, settings) => {
    const round = (value) => Math.round(value * 10) / 10;
    const zoom = Number(getComputedStyle(document.documentElement).zoom) || 1;
    const visible = (node) => node.getClientRects().length > 0
      && node.checkVisibility({ checkVisibilityCSS: true, checkOpacity: true })
      && !node.closest('[hidden], [aria-hidden="true"]')
      && getComputedStyle(node).pointerEvents !== 'none';
    const describe = (node) => ({
      tag: node.tagName.toLowerCase(),
      classes: typeof node.className === 'string' ? node.className.trim().split(/\s+/).slice(0, 3).join('.') : '',
      name: (node.getAttribute('aria-label') || node.textContent || node.tagName).replace(/\s+/g, ' ').trim().slice(0, 50)
    });
    // A checkbox/radio is judged by its label; nested targets are judged once, by the outermost.
    // A disabled control is not a target (WCAG 2.5.8's inactive exception) and is only counted.
    const visibleNodes = [...root.querySelectorAll(settings.candidates)].filter(visible);
    const isInactive = (node) => node.matches(':disabled, [aria-disabled="true"]')
      || node.closest('[aria-disabled="true"], fieldset[disabled]') !== null;
    const inactive = visibleNodes.filter(isInactive).length;
    const effective = visibleNodes
      .filter((node) => !isInactive(node))
      .map((node) => node.matches('input[type="checkbox"], input[type="radio"]') ? node.closest('label') ?? node : node);
    const targets = [...new Set(effective)]
      .filter((node, _index, all) => !all.some((other) => other !== node && other.contains(node)));
    const measured = [], exempt = [], bad = [], gaps = [];
    const seenStrict = new Set();
    for (const target of targets) {
      const rect = target.getBoundingClientRect();
      const width = rect.width / zoom, height = rect.height / zoom;
      if (width <= 0 || height <= 0) continue;
      const strict = settings.strict.filter((selector) => target.matches(selector));
      for (const selector of strict) seenStrict.add(selector);
      // WCAG 2.5.8's inline exception: a link inside prose is not a target, but it is counted.
      if (target.matches('a[href]') && !target.matches('.btn, [role="button"]') && target.closest('p, td, dd, li, th')) {
        exempt.push(describe(target).name);
        continue;
      }
      const excepted = settings.exceptions.filter((entry) => target.matches(entry.selector));
      const dense = excepted.length > 0;
      const floor = dense ? settings.exceptionFloor : settings.floor;
      const icon = target.textContent.trim() === '';
      const entry = { ...describe(target), w: round(width), h: round(height), floor, exceptions: excepted.map((entry) => entry.reason), icon, strict };
      measured.push(entry);
      // Strict: both axes clear the floor. A text control's width follows its text, so a narrow
      // text control is a real finding, not a rounding artifact; an exception's floor is 24.
      if (height + 0.01 < floor || width + 0.01 < floor) bad.push(entry);
    }
    // Dense neighbours in one parent keep 8px between their boxes (the 2.5.8 spacing exception).
    const denseByParent = new Map();
    for (const target of targets) {
      if (!settings.exceptions.some((entry) => target.matches(entry.selector))) continue;
      const parent = target.parentElement;
      if (!parent) continue;
      if (!denseByParent.has(parent)) denseByParent.set(parent, []);
      denseByParent.get(parent).push(target);
    }
    for (const group of denseByParent.values()) {
      const boxes = group.map((node) => node.getBoundingClientRect()).sort((a, b) => a.top - b.top);
      for (let index = 1; index < boxes.length; index += 1) {
        const gap = boxes[index].top - boxes[index - 1].bottom;
        if (gap < 8 - 0.01) gaps.push({ gap: round(gap), top: round(boxes[index].top) });
      }
    }
    return {
      controls: measured.length,
      exempt: exempt.length,
      inactive,
      badCount: bad.length,
      bad: bad.slice(0, 12),
      gaps: gaps.slice(0, 8),
      min: measured.reduce((low, entry) => ({ w: Math.min(low.w, entry.w), h: Math.min(low.h, entry.h) }), { w: Infinity, h: Infinity }),
      exceptions: [...new Set(measured.flatMap((entry) => entry.exceptions))],
      pinned: measured.filter((entry) => entry.strict.length),
      strictBad: bad.filter((entry) => entry.strict.length),
      missingStrict: settings.strict.filter((selector) => !seenStrict.has(selector))
    };
  }, settings);
  if (!result.controls) throw new Error(`${label}: the census measured no touch target in ${rootSelector}`);
  console.log(`browser-gate: touch census ${label}: ${result.controls} controls, min ${result.min.w}x${result.min.h}, ${result.badCount} under floor, ${result.exceptions.length} exception(s) in force, ${result.exempt} inline links exempt, ${result.inactive} inactive${result.badCount ? ` bad ${JSON.stringify(result.bad)}` : ''}${result.gaps.length ? ` dense-gap ${JSON.stringify(result.gaps)}` : ''}${result.pinned.length ? ` pinned ${JSON.stringify(result.pinned.map((entry) => ({ target: entry.strict.join(','), w: entry.w, h: entry.h })))}` : ''}`);
  if (result.missingStrict.length) touchFailures.push(`${label}: named control(s) never measured: ${result.missingStrict.join(', ')}`);
  if (result.badCount) touchFailures.push(`${label}: ${result.badCount} touch target(s) under floor: ${JSON.stringify(result.bad)}`);
  return result;
}
async function renderedAcceptance(label, surface, density, { overlay = false, selector = null, forcedColors = false, cssZoom = 1, expectedMachine = DEVICE.name, requiredText = null } = {}) {
  await page.mouse.move(0, 0);
  await page.waitForTimeout(waitBudget(200)); // Finish the existing interaction/sheet transition before reading its paint.
  const focusRoot = selector || (overlay ? '[role="dialog"]' : 'main#main, .login-wrap');
  const first = page.locator(focusRoot).last().locator('button:enabled:visible, input:not([disabled]):not([type="checkbox"]):visible, summary:visible').first();
  // CSS zoom can move an already-active native control below the fold. Establish keyboard mode
  // and expose that real control before collecting visible paint, including when focus is retained.
  await page.keyboard.press('Tab');
  await first.focus();
  await first.scrollIntoViewIfNeeded();
  const { value: facts, evidence: textPaintScope } = await withAuthorPaintScope(page, (authorPaintScope) => page.evaluate(async ({ surface, density, overlay, selector, expectedMachine, requiredText, authorPaintScope, destinationBySurface, destinationLabels, railLabels, phoneLabels, deviceTabCount }) => {
    const visible = (el) => el.getClientRects().length > 0 &&
      el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
      !el.closest('[hidden], [aria-hidden="true"]');
    const main = document.querySelector('main#main, .login-wrap');
    const root = selector ? document.querySelector(selector) : overlay ? [...document.querySelectorAll('[role="dialog"]')].filter(visible).at(-1) : main;
    if (!root || !main) throw new Error('No active surface to measure');
    if (main.dataset.uiSurface !== surface || main.dataset.uiDensity !== density) {
      throw new Error(`Wrong active surface: ${main.dataset.uiSurface}/${main.dataset.uiDensity}, wanted ${surface}/${density}`);
    }
    const style = (el) => getComputedStyle(el);
    const zoom = Number(style(document.documentElement).zoom) || 1;
    const box = (el) => ({ width: el.getBoundingClientRect().width / zoom, height: el.getBoundingClientRect().height / zoom });
    const roots = !overlay && !selector ? [root, document.querySelector('.topbar'), document.querySelector('nav.rail')].filter(Boolean) : [root];
    const elements = roots.flatMap((region) => [...region.querySelectorAll('*')])
      // xterm's screen-reader layer is a visually hidden mirror of the terminal rows: its text is
      // painted `color: transparent` under a `scaleX()` row transform. Nobody reads it by sight,
      // so a contrast measurement of it is meaningless, and its transform is not a paint-geometry
      // defect to report. Skipping exactly this subtree keeps every visible element measured.
      .filter((el) => !el.closest('.xterm-accessibility'));
    const text = elements.filter((el) => visible(el) &&
      ([...el.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && node.textContent.trim()) || el.matches('input:not([type="checkbox"]):not([type="radio"]), textarea')));
    if (text.length < 2) throw new Error('Active content has no readable text');
    // Native checkbox/radio glyphs keep their geometry; measure their clickable label target.
    const controls = elements.filter((el) => el.matches('button, summary, input, select, textarea, a.btn') && visible(el));
    const minimumControl = innerWidth < 640 ? 40 : 32;
    const short = controls.flatMap((el) => {
      const target = el.matches('input[type="checkbox"], input[type="radio"]') ? el.closest('label') ?? el : el;
      return box(target).height + .01 < minimumControl ? [{ name: (el.getAttribute('aria-label') || el.textContent || el.tagName).trim().slice(0, 60), ...box(target) }] : [];
    });
    const small = text.filter((el) => parseFloat(style(el).fontSize) < 12).map((el) => ({ text: el.textContent.trim().slice(0, 40), size: style(el).fontSize }));
    const serif = text.filter((el) => /\b(Georgia|Times|Cambria|Palatino)\b|(^|[, ])serif([, ]|$)/i.test(style(el).fontFamily)).map((el) => style(el).fontFamily);
    const sizes = (selector, want) => [...root.querySelectorAll(selector)].filter(visible).map((el) => ({
      selector, text: el.textContent.trim().slice(0, 40), size: parseFloat(style(el).fontSize), want
    }));
    const status = sizes('.fleet-state, .system-status, .machine-menu-state, .chip-ok, .chip-warn, .chip-bad', 13);
    const meta = sizes('.memory-meta, .token-facts, .fleet-verdict, .facts dt, .service-meta, .forward-meta', 12);
    const rail = document.querySelector('.workspace-sidebar'), mainRect = main.getBoundingClientRect(), railRect = rail && visible(rail) ? rail.getBoundingClientRect() : null;
    const forced = matchMedia('(forced-colors: active)').matches;
    // AA on the actual composited background, including disabled descriptions and text in controls.
    const colorCanvas = new OffscreenCanvas(1, 1).getContext('2d', { willReadFrequently: true });
    const rgba = (value) => {
      // A rejected assignment retains fillStyle. Two different sentinels distinguish rejection
      // from a valid colour that happens to equal either sentinel.
      colorCanvas.fillStyle = '#010203';
      colorCanvas.fillStyle = value;
      const first = colorCanvas.fillStyle;
      colorCanvas.fillStyle = '#fefdfc';
      colorCanvas.fillStyle = value;
      const normalized = colorCanvas.fillStyle;
      if (first !== normalized) throw new Error(`contrast: invalid paint color ${value}`);
      // Read RGB opaquely so unpremultiplying an 8-bit alpha channel cannot distort the colour.
      let alpha = 1, opaque = normalized;
      const commaAlpha = /^rgba\(.+,\s*([\d.eE+-]+)(%?)\)$/.exec(normalized);
      const slashAlpha = /\/\s*([\d.eE+-]+)(%?)\s*\)$/.exec(normalized);
      if (commaAlpha || slashAlpha) {
        const match = commaAlpha || slashAlpha;
        alpha = Number(match[1]) / (match[2] === '%' ? 100 : 1);
        opaque = commaAlpha ? normalized.replace(/,[^,]+\)$/, ', 1)') : normalized.replace(/\/[^/]+\)$/, '/ 1)');
      }
      if (!Number.isFinite(alpha) || alpha < 0 || alpha > 1) throw new Error(`contrast: invalid paint color alpha ${value}`);
      colorCanvas.clearRect(0, 0, 1, 1);
      colorCanvas.fillStyle = opaque;
      colorCanvas.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = colorCanvas.getImageData(0, 0, 1, 1).data;
      if (a !== 255) throw new Error(`contrast: invalid paint color serialization ${value}`);
      return { r, g, b, a: alpha };
    };
    const clear = { r: 0, g: 0, b: 0, a: 0 };
    const over = (front, back) => {
      const a = front.a + back.a * (1 - front.a);
      const channel = (key) => a === 0 ? 0 : (front[key] * front.a + back[key] * back.a * (1 - front.a)) / a;
      return { r: channel('r'), g: channel('g'), b: channel('b'), a };
    };
    const paints = new WeakMap();
    // Only a globally proved absence of authored fill/all declarations can establish this UA mapping.
    let forcedFillProvenance = null;
    const proveDefaultTextFillProvenance = () => {
      if (forcedFillProvenance === true) return;
      const sheets = new Set(), roots = new Set(), animations = new Set();
      const reject = (reason) => { throw new Error(`contrast: unsupported paint text-fill provenance ${reason}`); };
      const inspectStyle = (declaration) => {
        if (!declaration || typeof declaration.getPropertyValue !== 'function') reject('unreadable declaration');
        if (declaration.getPropertyValue('-webkit-text-fill-color').trim() || declaration.getPropertyValue('all').trim()) reject('authored fill/all declaration');
      };
      const inspectRules = (rules) => {
        if (!rules) reject('unreadable rule list');
        for (const rule of rules) {
          if ('style' in rule && rule.style) inspectStyle(rule.style);
          if (rule.type === CSSRule.IMPORT_RULE) {
            if (!rule.styleSheet) reject('unresolved import');
            inspectSheet(rule.styleSheet);
          }
          if ('cssRules' in rule) inspectRules(rule.cssRules);
        }
      };
      const inspectSheet = (sheet) => {
        if (!sheet) reject('unresolved stylesheet');
        if (sheets.has(sheet)) return;
        sheets.add(sheet);
        try { inspectRules(sheet.cssRules); }
        catch (error) {
          if (error instanceof Error && error.message.startsWith('contrast: unsupported paint')) throw error;
          reject('inaccessible stylesheet');
        }
      };
      const inspectAnimations = (root) => {
        if (typeof root.getAnimations !== 'function') reject('unreadable animation scope');
        let list;
        try { list = root.getAnimations(); }
        catch { reject('inaccessible animations'); }
        if (!Array.isArray(list)) reject('unknown animation list');
        for (const animation of list) {
          if (animations.has(animation)) continue;
          animations.add(animation);
          let frames;
          try {
            if (animation.effect === null) continue;
            if (!animation.effect || typeof animation.effect.getKeyframes !== 'function') reject('unknown animation effect');
            frames = animation.effect.getKeyframes();
          } catch (error) {
            if (error instanceof Error && error.message.startsWith('contrast: unsupported paint')) throw error;
            reject('unreadable animation keyframes');
          }
          if (!Array.isArray(frames)) reject('unknown animation keyframes');
          for (const frame of frames) {
            if (!frame || typeof frame !== 'object' || Array.isArray(frame)) reject('unreadable animation frame');
            if (Object.keys(frame).some((key) => ['webkittextfillcolor', 'all'].includes(key.replace(/-/g, '').toLowerCase()))) reject('authored animation fill/all declaration');
          }
        }
      };
      const inspectRoot = (root) => {
        if (roots.has(root)) return;
        roots.add(root);
        inspectAnimations(root);
        if (root.styleSheets) for (const sheet of root.styleSheets) inspectSheet(sheet);
        if (root.adoptedStyleSheets) for (const sheet of root.adoptedStyleSheets) inspectSheet(sheet);
        for (const node of root.querySelectorAll('*')) {
          if (node.hasAttribute('style')) inspectStyle(node.style);
          if (node.matches('style, link[rel~="stylesheet"]')) {
            if (!node.sheet) reject('unresolved owner stylesheet');
            inspectSheet(node.sheet);
          }
          if (node.shadowRoot) inspectRoot(node.shadowRoot);
          else if (node instanceof HTMLElement && node.localName.includes('-')) reject('uninspectable custom-element scope');
        }
      };
      inspectRoot(document);
      forcedFillProvenance = true; // Cache only within this synchronous sampler invocation.
    };
    const provenForcedCurrentColor = (node, cs) => {
      if (!matchMedia('(forced-colors: active)').matches || cs.forcedColorAdjust !== 'auto' || typeof node.computedStyleMap !== 'function') return false;
      let typedColor, typedFill;
      try {
        const typed = node.computedStyleMap();
        typedColor = typed.get('color')?.toString();
        typedFill = typed.get('-webkit-text-fill-color')?.toString();
      } catch { throw new Error('contrast: unsupported paint unavailable typed text-fill provenance'); }
      if (!typedColor || typedColor !== typedFill) return false;
      const scope = typeof authorPaintScope === 'undefined' ? null : authorPaintScope;
      if (!scope || scope.version !== 1 || scope.method !== 'cdp-pierced-dom' || !Number.isSafeInteger(scope.sequence) || scope.sequence <= 0 || scope.documentRoot !== document.documentElement) throw new Error('contrast: unsupported paint text-fill provenance author scope missing or stale live document');
      proveDefaultTextFillProvenance();
      return true;
    };
    // Bounded shadow non-effect proof, not a colour/selector waiver. Unknown or intersecting paint fails.
    const shadowTokens = (value, commas) => {
      const out = []; let depth = 0, token = '';
      for (const char of value) {
        if (char === '(') depth += 1;
        if (char === ')') { depth -= 1; if (depth < 0) throw new Error('contrast: malformed shadow parentheses'); }
        if (depth === 0 && (commas ? char === ',' : /\s/.test(char))) {
          if (token.trim()) out.push(token.trim()); token = '';
        } else token += char;
      }
      if (depth !== 0) throw new Error('contrast: malformed shadow parentheses');
      if (token.trim()) out.push(token.trim());
      return out;
    };
    const cssPixels = (value) => {
      if (!/^[+-]?(?:\d+\.?\d*|\.\d+)px$/.test(value) && !/^[+-]?0(?:\.0+)?$/.test(value)) throw new Error(`contrast: unsupported shadow length ${value}`);
      const number = parseFloat(value);
      if (!Number.isFinite(number)) throw new Error('contrast: nonfinite shadow geometry');
      return number;
    };
    const parsedShadows = new Map();
    const parseShadows = (value) => {
      if (parsedShadows.has(value)) return parsedShadows.get(value);
      const shadows = shadowTokens(value, true).map((part) => {
        const lengths = []; let inset = false, color = null;
        for (const token of shadowTokens(part, false)) {
          if (token === 'inset') { if (inset) throw new Error('contrast: repeated inset'); inset = true; }
          else if (/^[+-]?(?:\d+\.?\d*|\.\d+)(?:px)?$/.test(token)) lengths.push(cssPixels(token));
          else { if (color !== null) throw new Error(`contrast: unsupported shadow syntax ${part}`); color = rgba(token); }
        }
        if (color === null || lengths.length < 2 || lengths.length > 4 || (lengths[2] ?? 0) < 0) throw new Error(`contrast: unsupported shadow syntax ${part}`);
        return { inset, x: lengths[0], y: lengths[1], blur: lengths[2] ?? 0, spread: lengths[3] ?? 0, color };
      });
      if (!shadows.length) throw new Error('contrast: empty shadow syntax');
      parsedShadows.set(value, shadows); return shadows;
    };
    // Bounded single inset-bottom shadow: exactly one hard inset bottom-edge shadow
    // (x=0, y<0, blur=0, spread=0, opaque colour). compositePixels adds its colour as an
    // extra background candidate held to the same thresholds; not a whole-node waiver.
    // Approximation (registered, stricter side): ancestor shadow colours merge into ONE
    // candidate (an opaque colour occludes farther ancestors, so effectively the nearest
    // shadow ancestor wins) and the whole element must pass against every candidate
    // (min ratio), rather than a regional bottom-strip split.
    const singleInsetBottomShadow = (value) => {
      let shadows;
      try { shadows = parseShadows(value); } catch { return null; }
      if (shadows.length !== 1) return null;
      const [shadow] = shadows;
      return shadow.inset && shadow.x === 0 && shadow.y < 0 && shadow.blur === 0 && shadow.spread === 0 && shadow.color?.a === 1 ? shadow.color : null;
    };
    const diagnosticRect = (value) => Object.fromEntries(['left', 'top', 'right', 'bottom', 'width', 'height'].map((key) => [key, Number.isFinite(value[key]) ? value[key] : String(value[key])]));
    const diagnosticNode = (node) => {
      if (!node) return null;
      const cs = getComputedStyle(node);
      return { tag: node.tagName, id: node.id, class: node.getAttribute('class'), type: node.getAttribute('type'),
        box: diagnosticRect(node.getBoundingClientRect()), padding: ['Top', 'Right', 'Bottom', 'Left'].map((side) => cs[`padding${side}`]),
        border: ['Top', 'Right', 'Bottom', 'Left'].map((side) => ({ width: cs[`border${side}Width`], style: cs[`border${side}Style`] })),
        zoom: cs.zoom, opacity: cs.opacity, position: cs.position, overflowX: cs.overflowX, overflowY: cs.overflowY };
    };
    const paintDiagnostic = (node, kind, extra = {}) => ({ measuredNode: diagnosticNode(node), kind,
      root: diagnosticNode(node?.closest('[role="dialog"], main, .login-wrap')),
      activeDialogs: [...document.querySelectorAll('[role="dialog"]')].filter((dialog) => dialog.getClientRects().length > 0).map(diagnosticNode), ...extra });
    const rectValue = (value, node = null, kind = null, stage = 'region') => {
      const rect = { left: value.left, top: value.top, right: value.right, bottom: value.bottom };
      if (Object.values(rect).some((number) => !Number.isFinite(number)) || rect.right <= rect.left || rect.bottom <= rect.top) throw new Error(`contrast: unsupported empty/nonfinite shadow region ${JSON.stringify(paintDiagnostic(node, kind, { stage, region: diagnosticRect(value) }))}`);
      return rect;
    };
    const expandRect = (rect, amount) => ({ left: rect.left - amount, top: rect.top - amount, right: rect.right + amount, bottom: rect.bottom + amount });
    const intersectsRect = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
    const shadowZoom = (node) => {
      let scale = 1;
      for (let current = node; current; current = current.parentElement) {
        const cs = getComputedStyle(current);
        for (const property of ['transform', 'translate', 'rotate', 'scale', 'perspective']) if (cs[property] && cs[property] !== 'none') throw new Error(`contrast: unsupported shadow geometry ${property}=${cs[property]} ${JSON.stringify(paintDiagnostic(node, 'geometry', { geometryOwner: diagnosticNode(current) }))}`);
        const value = cs.zoom || '1', zoom = value === 'normal' ? 1 : /^\d+(?:\.\d+)?$/.test(value) ? Number(value) : NaN;
        if (!Number.isFinite(zoom) || zoom <= 0) throw new Error(`contrast: unsupported shadow zoom ${value} ${JSON.stringify(paintDiagnostic(node, 'geometry', { geometryOwner: diagnosticNode(current) }))}`);
        scale *= zoom;
      }
      if (!Number.isFinite(scale) || scale <= 0) throw new Error(`contrast: nonfinite effective shadow zoom ${JSON.stringify(paintDiagnostic(node, 'geometry'))}`);
      return scale;
    };
    const normalizeRadii = (box, radii) => {
      const width = box.right - box.left, height = box.bottom - box.top;
      const ratios = [1];
      for (const [size, sum] of [[width, radii[0].x + radii[1].x], [width, radii[3].x + radii[2].x], [height, radii[0].y + radii[3].y], [height, radii[1].y + radii[2].y]]) if (sum > 0) ratios.push(size / sum);
      const factor = Math.min(...ratios);
      return radii.map((radius) => ({ x: radius.x * factor, y: radius.y * factor }));
    };
    const radiusValue = (value, size, zoom) => {
      if (/^(?:\d+\.?\d*|\.\d+)%$/.test(value)) return Number(value.slice(0, -1)) * size / 100;
      const number = cssPixels(value) * zoom;
      if (number < 0) throw new Error('contrast: negative shadow radius');
      return number;
    };
    const roundedContains = (shape, rect) => {
      const box = shape.box;
      if (rect.left < box.left || rect.right > box.right || rect.top < box.top || rect.bottom > box.bottom) return false;
      const corners = [[box.left, box.top, 1, 1], [box.right, box.top, -1, 1], [box.right, box.bottom, -1, -1], [box.left, box.bottom, 1, -1]];
      return [[rect.left, rect.top], [rect.right, rect.top], [rect.right, rect.bottom], [rect.left, rect.bottom]].every(([x, y]) => corners.every(([edgeX, edgeY, sx, sy], index) => {
        const radius = shape.radii[index];
        if (radius.x === 0 || radius.y === 0) return true;
        const dx = (x - edgeX) * sx, dy = (y - edgeY) * sy;
        if (dx >= radius.x || dy >= radius.y) return true;
        return ((dx - radius.x) / radius.x) ** 2 + ((dy - radius.y) / radius.y) ** 2 <= 1;
      }));
    };
    let shadowShapes = new WeakMap();
    const shadowShape = (node) => {
      if (shadowShapes.has(node)) return shadowShapes.get(node);
      if (node === document.documentElement || node === document.body || node.getClientRects().length !== 1) throw new Error('contrast: unsupported root/fragmented shadow owner');
      const cs = getComputedStyle(node), zoom = shadowZoom(node), box = rectValue(node.getBoundingClientRect(), node, 'shadow owner', 'border box');
      if (cs.borderImageSource && cs.borderImageSource !== 'none') throw new Error('contrast: unsupported shadow border image');
      const radii = normalizeRadii(box, ['borderTopLeftRadius', 'borderTopRightRadius', 'borderBottomRightRadius', 'borderBottomLeftRadius'].map((property) => {
        const pair = cs[property].trim().split(/\s+/);
        if (pair.length < 1 || pair.length > 2) throw new Error('contrast: unsupported shadow radius syntax');
        return { x: radiusValue(pair[0], box.right - box.left, zoom), y: radiusValue(pair[1] ?? pair[0], box.bottom - box.top, zoom) };
      }));
      const border = ['borderLeftWidth', 'borderTopWidth', 'borderRightWidth', 'borderBottomWidth'].map((property) => {
        const number = cssPixels(cs[property]) * zoom;
        if (number < 0) throw new Error('contrast: negative shadow border width');
        return number;
      });
      const padding = rectValue({ left: box.left + border[0], top: box.top + border[1], right: box.right - border[2], bottom: box.bottom - border[3] }, node, 'shadow owner', 'padding box');
      const paddingRadii = normalizeRadii(padding, radii.map((radius, index) => ({ x: Math.max(0, radius.x - border[index === 0 || index === 3 ? 0 : 2]), y: Math.max(0, radius.y - border[index < 2 ? 1 : 3]) })));
      const value = { cs, zoom, outer: { box, radii }, padding: { box: padding, radii: paddingRadii } };
      shadowShapes.set(node, value); return value;
    };
    const intersectPaintRect = (a, b) => {
      const value = { left: Math.max(a.left, b.left), top: Math.max(a.top, b.top), right: Math.min(a.right, b.right), bottom: Math.min(a.bottom, b.bottom) };
      return value.right > value.left && value.bottom > value.top ? value : null;
    };
    const clipPaintRegions = (node, regions, kind) => {
      let clipped = regions.map((region) => intersectPaintRect(region, { left: 0, top: 0, right: innerWidth, bottom: innerHeight })).filter(Boolean);
      const original = regions;
      const clipOwners = [{ owner: { tag: 'viewport' }, rect: { left: 0, top: 0, right: innerWidth, bottom: innerHeight } }];
      for (let current = node; current && current !== document.documentElement; current = current.parentElement) {
        const cs = getComputedStyle(current);
        // Legacy clip applies to positioned boxes. A resolved empty rectangle has no painted area.
        // Keep the text's AA style record; do not recognize a class name or drop the node.
        if (cs.clip && cs.clip !== 'auto' && ['absolute', 'fixed'].includes(cs.position)) {
          const match = /^rect\(([^()]+)\)$/.exec(cs.clip);
          if (!match) throw new Error('contrast: unsupported legacy clip geometry');
          const values = match[1].includes(',') ? match[1].split(',').map((value) => value.trim()) : match[1].trim().split(/\s+/);
          if (values.length !== 4) throw new Error('contrast: unsupported legacy clip rectangle');
          const [top, right, bottom, left] = values.map(cssPixels);
          clipOwners.push({ owner: diagnosticNode(current), legacyClip: cs.clip });
          if (right <= left || bottom <= top) clipped = [];
          else throw new Error('contrast: unsupported nonempty legacy clip rectangle');
        }
        if (cs.clipPath && cs.clipPath !== 'none') throw new Error('contrast: unsupported clipping path');
        let clipX = ['hidden', 'clip', 'auto', 'scroll'].includes(cs.overflowX), clipY = ['hidden', 'clip', 'auto', 'scroll'].includes(cs.overflowY);
        if (current === document.body) {
          const htmlStyle = getComputedStyle(document.documentElement);
          if (htmlStyle.overflowX === 'visible') clipX = false; // Body overflow propagates to the already-intersected viewport.
          if (htmlStyle.overflowY === 'visible') clipY = false;
        }
        // Overflow clips descendants, not an element's own control boundary or focus outline.
        if (current === node && kind !== 'text') { clipX = false; clipY = false; }
        if (!clipX && !clipY) continue;
        // Chromium 159 UA-defaults <img> to `overflow-clip-margin: content-box`, a zero-length
        // visual-box offset that is geometrically identical to the initial `0px`. Accept only
        // that zero case; a nonzero margin or a different box can change the painted clip region.
        if (cs.overflowClipMargin && !cs.overflowClipMargin.split(/\s+/).every((token) => token === 'content-box' || /^0(?:\.0+)?(?:px)?$/.test(token))) throw new Error('contrast: unsupported clipping geometry');
        if (!['block', 'flow-root', 'flex', 'grid', 'inline-block', 'inline-flex', 'inline-grid', 'list-item'].includes(cs.display)) throw new Error(`contrast: unsupported overflow clipping box ${cs.display}`);
        // A fixed/absolute descendant can escape an overflow ancestor that is outside its containing block.
        // Ignoring an uncertain clip keeps the possible painted region larger; it cannot waive a shadow.
        let escaped = false;
        for (let child = node; child && child !== current; child = child.parentElement) {
          const childStyle = getComputedStyle(child);
          if (childStyle.position === 'fixed') { escaped = true; break; }
          if (childStyle.position === 'absolute') {
            let containing = child.parentElement;
            while (containing && getComputedStyle(containing).position === 'static') {
              if (getComputedStyle(containing).contain && getComputedStyle(containing).contain !== 'none') throw new Error('contrast: unsupported clipping containing block');
              containing = containing.parentElement;
            }
            if (!containing || !(containing === current || current.contains(containing))) { escaped = true; break; }
          }
        }
        if (escaped) continue;
        const box = current.getBoundingClientRect(), zoom = shadowZoom(current);
        const border = ['borderLeftWidth', 'borderTopWidth', 'borderRightWidth', 'borderBottomWidth'].map((property) => cssPixels(cs[property]) * zoom);
        // The padding box conservatively includes any scrollbar area: this over-approximates possible text paint.
        const clip = { left: clipX ? box.left + border[0] : -Infinity, right: clipX ? box.right - border[2] : Infinity,
          top: clipY ? box.top + border[1] : -Infinity, bottom: clipY ? box.bottom - border[3] : Infinity };
        clipOwners.push({ owner: diagnosticNode(current), rect: diagnosticRect(clip) });
        clipped = clipped.map((region) => intersectPaintRect(region, clip)).filter(Boolean);
      }
      if (kind !== 'text') {
        // A control boundary or focus ring must remain complete; do not crop a negative case into a pass.
        if (clipped.length !== original.length || clipped.some((region, index) => Object.keys(region).some((key) => region[key] !== original[index][key]))) throw new Error(`contrast: clipped ${kind} paint region ${JSON.stringify(paintDiagnostic(node, kind, { original, clipped, clipOwners }))}`);
        return original;
      }
      return clipped;
    };
    const measuredShadowRegions = (node, kind) => {
      const cs = getComputedStyle(node), zoom = shadowZoom(node);
      const rawBox = node.getBoundingClientRect();
      // A text node flexed/clipped to zero area paints nothing: there is no shadow region to
      // prove, and the range-rects filter below already treats zero rects as absent. Only a
      // zero-area TEXT node skips; controls/focus on an empty box stay hard errors.
      if (kind === 'text' && Object.values(rawBox.toJSON()).every(Number.isFinite) && (rawBox.right <= rawBox.left || rawBox.bottom <= rawBox.top)) return [];
      const box = rectValue(rawBox, node, kind, 'measured border box');
      let regions;
      if (kind === 'focus') {
        const width = cssPixels(cs.outlineWidth) * zoom, offset = cssPixels(cs.outlineOffset) * zoom;
        if (cs.outlineStyle !== 'solid' || width <= 0 || offset < 0) throw new Error('contrast: unsupported focus shadow region');
        const inner = expandRect(box, offset), outer = expandRect(inner, width);
        regions = [
          { left: outer.left, top: outer.top, right: outer.right, bottom: inner.top },
          { left: outer.left, top: inner.bottom, right: outer.right, bottom: outer.bottom },
          { left: outer.left, top: inner.top, right: inner.left, bottom: inner.bottom },
          { left: inner.right, top: inner.top, right: outer.right, bottom: inner.bottom }
        ];
      } else if (kind === 'control') {
        // Include the boundary's adjacent background; an outer shadow on this control cannot be waived.
        regions = [expandRect(box, 1)];
      } else if (kind === 'text') {
        if (node.matches('input, select, textarea')) {
          const inset = ['Left', 'Top', 'Right', 'Bottom'].map((side) => (cssPixels(cs[`border${side}Width`]) + cssPixels(cs[`padding${side}`])) * zoom);
          regions = [rectValue({ left: box.left + inset[0], top: box.top + inset[1], right: box.right - inset[2], bottom: box.bottom - inset[3] }, node, kind, 'inset text box')];
        } else {
          const range = document.createRange(); range.selectNodeContents(node);
          regions = [...range.getClientRects()].filter((rect) => rect.width > 0 && rect.height > 0).map((rect) => rectValue(rect, node, kind, 'text range'));
          if (!regions.length) throw new Error(`contrast: unsupported empty text shadow region ${JSON.stringify(paintDiagnostic(node, kind, { stage: 'text range', regions }))}`);
        }
      } else throw new Error(`contrast: unsupported shadow measurement kind ${kind}`);
      // A physical-pixel guard covers antialiasing at curved/hard edges and strict boundary contact.
      return clipPaintRegions(node, regions.map((rect) => expandRect(rectValue(rect, node, kind, 'guarded region'), 1)), kind);
    };
    const proveShadowNonEffect = (node, own, regions, measuredNode, kind) => {
      const shape = shadowShape(node);
      for (const shadow of parseShadows(own.shadow)) {
        if (!shadow.inset) {
          if (own.bg.a !== 1 || shape.cs.backgroundClip !== 'border-box' || !regions.every((region) => roundedContains(shape.outer, region))) throw new Error(`contrast: unsupported overlapping outer shadow on ${node.tagName}.${node.className} ${JSON.stringify(paintDiagnostic(measuredNode, kind, { regions, shadowOwner: diagnosticNode(node), shape: { outer: shape.outer, padding: shape.padding }, shadow: own.shadow, opacity: own.opacity, background: own.bg }))}`);
        } else {
          // Only a parsed hard axis marker has a bounded hole model. Blur/spread/mixed offsets stay unsupported.
          if (shadow.blur !== 0 || shadow.spread !== 0 || (shadow.x !== 0 && shadow.y !== 0)) throw new Error('contrast: unsupported inset shadow geometry');
          const x = shadow.x * shape.zoom, y = shadow.y * shape.zoom;
          const hole = { box: { left: shape.padding.box.left + x, top: shape.padding.box.top + y, right: shape.padding.box.right + x, bottom: shape.padding.box.bottom + y }, radii: shape.padding.radii };
          if (!regions.every((region) => !intersectsRect(region, shape.padding.box) || roundedContains(hole, region)) && !singleInsetBottomShadow(own.shadow)) throw new Error(`contrast: unsupported overlapping inset shadow on ${node.tagName}.${node.className}`);
        }
      }
    };
    const paint = (node) => {
      if (paints.has(node)) return paints.get(node);
      const cs = getComputedStyle(node);
      // These paints cannot be inferred from solid ancestral colours. A diagnostic is a failure,
      // never an omitted node or an invented opaque background.
      for (const [property, ordinary] of [['backgroundImage', 'none'], ['filter', 'none'], ['backdropFilter', 'none'],
        ['mixBlendMode', 'normal'], ['backgroundBlendMode', 'normal'], ['maskImage', 'none'],
        ['textShadow', 'none']]) {
        const value = cs[property];
        if (value && value !== ordinary) throw new Error(`contrast: unsupported paint ${property}=${value} on ${node.tagName}.${node.className}`);
      }
      if (cs.backgroundClip.includes('text')) throw new Error('contrast: unsupported paint backgroundClip=text');
      if (cs.webkitTextFillColor && cs.webkitTextFillColor !== cs.color && !provenForcedCurrentColor(node, cs)) throw new Error(`contrast: unsupported paint webkitTextFillColor=${cs.webkitTextFillColor}`);
      const opacity = Number(cs.opacity);
      if (!Number.isFinite(opacity) || opacity < 0 || opacity > 1) throw new Error(`contrast: unsupported paint opacity=${cs.opacity}`);
      const shadow = cs.boxShadow || 'none';
      const value = { bg: rgba(cs.backgroundColor), opacity, shadow, shadowBg: shadow !== 'none' ? singleInsetBottomShadow(shadow) : null };
      paints.set(node, value);
      return value;
    };
    const compositePixels = (node, foreground, outside = false, kind = 'text') => {
      const html = document.documentElement, body = document.body;
      // The root background (or propagated body background) paints the canvas, outside the
      // element opacity groups. Do not paint it a second time as a child-layer background.
      const htmlPaint = paint(html), bodyPaint = paint(body);
      if (htmlPaint.shadow !== 'none' || bodyPaint.shadow !== 'none') throw new Error('contrast: unsupported root canvas shadow');
      const propagated = htmlPaint.bg.a === 0;
      const canvas = over(propagated ? bodyPaint.bg : htmlPaint.bg, { r: 255, g: 255, b: 255, a: 1 });
      let front = foreground, back = clear, shadowBack = clear, hasShadow = false, regions = null;
      for (let current = node; current; current = current.parentElement) {
        const own = paint(current);
        if (own.shadow !== 'none') { regions ??= measuredShadowRegions(node, kind); proveShadowNonEffect(current, own, regions, node, kind); }
        const excluded = (outside && current === node) || current === html || (propagated && current === body);
        const bg = excluded ? clear : own.bg;
        const shadowContribution = !excluded && own.shadowBg ? over(own.shadowBg, own.bg) : bg;
        if (!excluded && own.shadowBg) hasShadow = true;
        front = over(front, bg);
        back = over(back, bg);
        shadowBack = over(shadowBack, shadowContribution);
        // CSS opacity is applied to the composited group, including its own background, before
        // that group is placed over its parent's background.
        front = { ...front, a: front.a * own.opacity };
        back = { ...back, a: back.a * own.opacity };
        shadowBack = { ...shadowBack, a: shadowBack.a * own.opacity };
      }
      const finish = (pixel) => {
        const result = over(pixel, canvas);
        return { r: Math.round(result.r), g: Math.round(result.g), b: Math.round(result.b), a: 1 };
      };
      const background = finish(back);
      return { foreground: finish(front), background, backgrounds: hasShadow ? [background, finish(shadowBack)] : [background] };
    };
    const lum = (c) => [c.r, c.g, c.b].map((v) => v / 255).map((v) => v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4).reduce((sum, v, i) => sum + v * [.2126, .7152, .0722][i], 0);
    const contrast = (a, b) => (Math.max(lum(a), lum(b)) + .05) / (Math.min(lum(a), lum(b)) + .05);
    const requiredTextPaint = [];
    const lowContrast = text.flatMap((el) => {
      const cs = style(el), pixels = compositePixels(el, rgba(cs.color));
      const ratio = Math.min(...pixels.backgrounds.map((background) => contrast(pixels.foreground, background)));
      const minimum = parseFloat(cs.fontSize) >= 24 || (parseFloat(cs.fontSize) >= 18.6667 && Number(cs.fontWeight) >= 700) ? 3 : 4.5;
      const sample = { text: el.textContent.trim().slice(0, 50), ratio, minimum };
      if (requiredText && el.matches(requiredText.selector) && measuredShadowRegions(el, 'text').length) {
        requiredTextPaint.push({ ...sample, ...pixels });
      }
      return ratio + .005 < minimum ? [sample] : [];
    });
    const afterFrame = () => new Promise((resolve) => requestAnimationFrame(() => resolve()));
    // A painted control can sit past the fold of its own scroller: at 390 the runs form's command
    // input is reachable by scrolling `main.workspace-content`, yet its paint region was cropped by
    // that very scroller and reported as a contrast failure. Reveal ONLY a control cropped by an
    // ancestor that can actually scroll; a fixed overlay or an overflow:hidden box is not a
    // scroller, so those remain real failures. Every scroll offset is restored after the sample.
    const revealScrollableClip = (node) => {
      const owners = [];
      for (let current = node.parentElement; current && current !== document.documentElement; current = current.parentElement) {
        const cs = getComputedStyle(current);
        if (!['auto', 'scroll'].includes(cs.overflowY) && !['auto', 'scroll'].includes(cs.overflowX)) continue;
        const outer = current.getBoundingClientRect(), inner = node.getBoundingClientRect();
        if (inner.top < outer.top - .5 || inner.bottom > outer.bottom + .5 || inner.left < outer.left - .5 || inner.right > outer.right + .5) owners.push(current);
      }
      if (!owners.length) return null;
      const offsets = [];
      for (const current of [...owners, document.scrollingElement].filter(Boolean)) offsets.push([current, current.scrollTop, current.scrollLeft]);
      node.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
      shadowShapes = new WeakMap(); // cached shadow geometry belongs to the pre-scroll frame
      return () => {
        for (const [current, top, left] of offsets) { current.scrollTop = top; current.scrollLeft = left; }
        shadowShapes = new WeakMap();
      };
    };
    const nonTextContrast = [];
    for (const el of controls) {
      const cs = style(el);
      if (el.matches(':disabled') || el.getAttribute('aria-disabled') === 'true') continue; // Inactive controls retain the separate text/size checks.
      // The rendered matrix measures PAINT, so only a control inside the current viewport has a
      // complete boundary to composite. A control scrolled out of (or across) the frame is covered
      // by the size, overflow and hit-area checks instead; cropping its paint here was a stale
      // expectation, not a contrast failure. On-screen controls are still measured without waiver.
      const painted = el.getBoundingClientRect();
      if (painted.top - 2 < 0 || painted.left - 2 < 0 || painted.bottom + 2 > innerHeight || painted.right + 2 > innerWidth) continue;
      const field = el.matches('input:not([type="checkbox"]):not([type="radio"]), select, textarea');
      const primary = el.matches('button.primary, a.btn.primary');
      if (!field && !primary) continue;
      const restore = revealScrollableClip(el);
      if (restore) await afterFrame();
      try {
        if (primary && forced) {
          for (const side of ['Top', 'Right', 'Bottom', 'Left']) {
            const pixels = compositePixels(el, rgba(cs[`border${side}Color`]), true, 'control');
            const ratio = Math.min(...pixels.backgrounds.map((background) => contrast(pixels.foreground, background)));
            if (parseFloat(cs[`border${side}Width`]) < 1 || cs[`border${side}Style`] !== 'solid' || ratio + .005 < 3) {
              nonTextContrast.push({ name: (el.getAttribute('aria-label') || el.textContent || el.tagName).trim().slice(0, 50), side, ratio, minimum: 3, kind: 'primary control boundary' });
            }
          }
        } else {
          const color = field ? cs.borderTopColor : cs.backgroundColor;
          const pixels = compositePixels(el, rgba(color), true, 'control');
          const ratio = Math.min(...pixels.backgrounds.map((background) => contrast(pixels.foreground, background)));
          if ((field && (parseFloat(cs.borderTopWidth) < 1 || cs.borderTopStyle !== 'solid')) || ratio + .005 < 3) {
            nonTextContrast.push({ name: (el.getAttribute('aria-label') || el.textContent || el.tagName).trim().slice(0, 50), ratio, minimum: 3, kind: field ? 'input boundary' : 'primary control fill' });
          }
        }
      } finally {
        if (restore) { restore(); await afterFrame(); }
      }
    }
    const paintedTextNodes = text.filter((el) => measuredShadowRegions(el, 'text').length > 0).length;
    const paintedControls = controls.filter((el) => clipPaintRegions(el, [rectValue(el.getBoundingClientRect(), el, 'text', 'control census')], 'text').length > 0).length;
    if (!paintedTextNodes || !paintedControls) throw new Error('Active scene has no actually painted text or controls');
    const frames = [...main.querySelectorAll('.page')].filter(visible).map((el) => {
      const parent = el.parentElement, ps = style(parent), cs = style(el);
      return { ...box(el), maxWidth: cs.maxWidth, parentWidth: parent.clientWidth - parseFloat(ps.paddingLeft) - parseFloat(ps.paddingRight),
        padding: cs.paddingLeft, gap: cs.rowGap };
    });
    const headings = [...main.querySelectorAll('h1')].filter(visible).map((el) => ({ text: el.textContent.trim(), size: style(el).fontSize, line: style(el).lineHeight, weight: style(el).fontWeight }));
    const toolHeadings = [...main.querySelectorAll('.device-content .page-head[data-heading-level="2"] h2')].filter(visible).map((el) => ({ text: el.textContent.trim(), size: style(el).fontSize, line: style(el).lineHeight, weight: style(el).fontWeight }));
    // The contract names each destination's page heading: `self` is its own label, `parent` is
    // its parent destination's label (a Device tab's h1 names the Device destination), and any
    // other value falls back to the destination's own label. Only a surface with no destination
    // falls back to the selected machine's name.
    const destination = destinationBySurface[surface] ?? null;
    const expectedHeading = destination === null
      ? expectedMachine
      : destination.heading.h1 === 'self'
        ? destination.label
        : destination.heading.h1 === 'parent'
          ? destinationLabels[destination.parent] ?? expectedMachine
          : destination.label;
    const navigation = [...document.querySelectorAll('nav.rail button.rail-btn')].map((el) => el.textContent.trim());
    // THE CURRENT MARKER IS COUNTED PER NAV LANDMARK, not per document: the rail, the phone bar,
    // the Device tab strip and a page's breadcrumb each name a location in their own group. The
    // drawer may sit off canvas with its own marker while the phone bar carries another.
    const navs = [...document.querySelectorAll('nav')].filter(visible).map((nav) => {
      const r = nav.getBoundingClientRect();
      return {
        label: nav.getAttribute('aria-label') || '',
        onScreen: r.width > 0 && r.height > 0 && r.right > 0 && r.left < innerWidth && r.bottom > 0 && r.top < innerHeight,
        current: [...nav.querySelectorAll('[aria-current="page"]')].filter(visible)
          .map((el) => el.getAttribute('data-destination') || (el.textContent || '').trim()),
        destinations: [...nav.querySelectorAll('[data-destination]')].filter(visible)
          .map((el) => el.getAttribute('data-destination'))
      };
    });
    const phoneBar = [...document.querySelectorAll('nav.mobile-tabbar .mobile-tab')].map((el) => ({
      id: el.getAttribute('data-destination'),
      label: (el.textContent || '').trim()
    }));
    const toggle = document.querySelector('.workspace-nav-toggle');
    if (!overlay && !selector && surface !== 'signin' && frames.length === 0) throw new Error('No visible page frame');
    const requiredRole = (selector, role, property, want) => {
      const nodes = [...(root.matches(selector) ? [root] : []), ...root.querySelectorAll(selector)];
      if (!nodes.length || nodes.some((node) => !visible(node))) throw new Error(`Missing visible semantic role ${role}: ${selector}`);
      return nodes.map((node) => [role, node, property, want]);
    };
    const whitePlane = (selector) => [
      ...requiredRole(selector, 'surface', 'backgroundColor', 'rgb(255, 255, 255)'),
      ...requiredRole(selector, 'border', 'borderTopColor', 'rgb(236, 236, 240)')
    ];
    let surfaceRoles;
    if (surface === 'machine' && !overlay && !selector) {
      surfaceRoles = [
        ...whitePlane('.system-section'),
        ...requiredRole('.system-section .card.system-update', 'system update canvas', 'backgroundColor', 'rgb(255, 255, 255)'),
        ...['Top', 'Right', 'Bottom', 'Left'].flatMap((side) => requiredRole('.system-section .card.system-update', 'system update border', `border${side}Width`, '0px'))
      ];
    } else if (surface === 'activity' && !overlay && (!selector || root.matches('.activity-inspector'))) {
      surfaceRoles = selector ? whitePlane('.activity-inspector') : [
        ...requiredRole('.panel.activity-panel.is-record', 'activity wrapper', 'backgroundColor', 'rgba(0, 0, 0, 0)'),
        ...['Top', 'Right', 'Bottom', 'Left'].flatMap((side) => requiredRole('.panel.activity-panel.is-record', 'activity wrapper border', `border${side}Width`, '0px')),
        ...requiredRole('.activity-filterbar', 'filterbar', 'backgroundColor', 'rgba(0, 0, 0, 0)'),
        ...requiredRole('.activity-filterbar', 'filterbar border', 'borderTopColor', 'rgb(236, 236, 240)'),
        ...whitePlane('.activity-record'),
        ...(matchMedia('(min-width: 1024px)').matches ? whitePlane('.activity-inspector') : [])
      ];
    } else {
      surfaceRoles = [
        ['surface', root.querySelector('.card, .panel') ?? (overlay ? root : null), 'backgroundColor', 'rgb(255, 255, 255)'],
        ['border', root.querySelector('.card:not(.is-current), .panel'), 'borderTopColor', 'rgb(236, 236, 240)']
      ];
    }
    const secondary = root.querySelector('.hint, .page-description, .page-sub');
    const selectedRunAge = innerWidth < 640 && secondary?.matches('.runs-row-active .runs-started .hint');
    const roles = [
      ['canvas', document.body, 'backgroundColor', 'rgb(255, 255, 255)'],
      ['ink', document.body, 'color', 'rgb(29, 29, 31)'],
      ['secondary', secondary, 'color', selectedRunAge ? 'rgb(105, 105, 110)' : 'rgb(105, 105, 110)'],
      ['helper', root.querySelector('.session-card-age, .plugin-path, .token-id code, .audit-age, .fleet-empty'), 'color', 'rgb(105, 105, 110)'],
      ...surfaceRoles,
      ['accent', root.querySelector('button.primary:not(:disabled)'), 'backgroundColor', 'rgb(29, 29, 31)'],
      ['error', root.querySelector('.error'), 'color', 'rgb(192, 57, 43)'],
      ['sidebar', rail, 'backgroundColor', 'rgb(255, 255, 255)'],
      ['sidebar ink', rail, 'color', 'rgb(29, 29, 31)']
    ].filter(([, el]) => el && visible(el)).map(([role, el, property, want]) => ({ role, actual: style(el)[property], want }));
    return { surface, density, forcedColors: forced, reducedMotion: matchMedia('(prefers-reduced-motion: reduce)').matches,
      goalFonts: [...root.querySelectorAll('.session-card-goal-text')].filter(visible).map((el) => style(el).fontFamily),
      globalClip: [document.documentElement, document.body].filter((el) => ['hidden', 'clip'].includes(style(el).overflowX)).map((el) => el.tagName),
      cssZoom: zoom, viewport: innerWidth, documentWidth: document.documentElement.scrollWidth,
      rail: railRect ? { width: railRect.width / zoom, left: railRect.left / zoom, right: railRect.right / zoom, top: railRect.top / zoom } : null,
      main: { width: main.clientWidth, height: main.clientHeight, left: mainRect.left / zoom, bottom: mainRect.bottom / zoom }, frames, bodyFont: style(document.body).fontFamily, bodySize: style(document.body).fontSize,
      headings, toolHeadings, browserMode: !!main.querySelector('.browser-pane')?.checkVisibility({ checkVisibilityCSS: true }), expectedHeading, navigation, navs, phoneBar,
      destination: destination ? { id: destination.id, h2: destination.heading.h2 } : null,
      navigationToggle: toggle && visible(toggle), minimumControl,
      textNodes: text.length, controls: controls.length, paintedTextNodes, paintedControls, short, small, serif, status, meta, roles, lowContrast, nonTextContrast,
      ...(requiredText ? { requiredTextPaint } : {}) };
  }, { surface, density, overlay, selector, expectedMachine, requiredText, authorPaintScope, destinationBySurface: DESTINATION_BY_SURFACE, destinationLabels: DESTINATION_LABELS, railLabels: RAIL_LABELS, phoneLabels: PHONE_LABELS, deviceTabCount: DEVICE_TAB_COUNT }));
  if (requiredText && facts.requiredTextPaint.length !== requiredText.count) {
    throw new Error(`${label}: expected ${requiredText.count} painted text nodes matching ${requiredText.selector}, got ${JSON.stringify(facts.requiredTextPaint)}`);
  }
  if (requiredText?.background && facts.requiredTextPaint.some(({ background }) =>
    [background.r, background.g, background.b].join(',') !== requiredText.background.join(','))) {
    throw new Error(`${label}: unexpected background behind ${requiredText.selector}: ${JSON.stringify(facts.requiredTextPaint)}`);
  }
  if (facts.forcedColors !== forcedColors || facts.cssZoom !== cssZoom) throw new Error(`${label}: measured media/zoom differs from the requested scene: ${facts.forcedColors}/${facts.cssZoom}`);
  if (!overlay && !selector && facts.globalClip.length) throw new Error(`${label}: global horizontal clipping on ${facts.globalClip.join(', ')}`);
  if (facts.documentWidth > facts.viewport + 1) throw new Error(`${label}: document overflows ${facts.documentWidth}/${facts.viewport}`);
  if (facts.bodySize !== '14px' || !/system-ui|sans-serif/.test(facts.bodyFont)) throw new Error(`${label}: body is not system sans 14px`);
  if (surface === 'terminal' && !overlay && !selector && (facts.goalFonts.length !== 1 || !/system-ui|sans-serif/.test(facts.goalFonts[0]) || /(^|[, ])serif([, ]|$)/i.test(facts.goalFonts[0]))) throw new Error(`${label}: terminal goal is not rendered in system sans: ${JSON.stringify(facts.goalFonts)}`);
  for (const key of ['short', 'small', 'serif', 'lowContrast', 'nonTextContrast']) {
    if (facts[key].length) throw new Error(`${label}: ${key}: ${JSON.stringify(facts[key].slice(0, 6))}`);
  }
  for (const entry of [...facts.status, ...facts.meta]) {
    if (entry.size !== entry.want) throw new Error(`${label}: type role ${JSON.stringify(entry)}`);
  }
  // Forced colors deliberately maps palette roles to system colors; retain geometry and AA checks.
  if (!facts.forcedColors) {
    const _mm = facts.roles.filter((role) => role.actual !== role.want);
    if (_mm.length) throw new Error(`${label}: ROLE_MISMATCHES ${JSON.stringify(_mm)}`);
  }
  if (!overlay && !selector && surface !== 'signin') {
    if (facts.headings.length !== 1 || facts.headings[0].text !== facts.expectedHeading) throw new Error(`${label}: wrong sole page/context h1 ${JSON.stringify(facts.headings)}`);
    const title = facts.headings[0];
    if (title.size !== '28px' || title.line !== '36px' || title.weight !== '650') throw new Error(`${label}: page title is not A3 28/36/650 ${JSON.stringify(title)}`);
    if (facts.destination && facts.destination.h2 !== null) {
      // The contract owns each tab's tool heading; Screen's second view is the one exception, named
      // Browser rather than the tab's default view. Typography (18/26/600) and the single h2 stay.
      const expectedTool = facts.browserMode ? 'Browser' : facts.destination.h2;
      if (facts.toolHeadings.length !== 1 || facts.toolHeadings[0].text !== expectedTool || facts.toolHeadings[0].size !== '18px' || facts.toolHeadings[0].line !== '26px' || facts.toolHeadings[0].weight !== '600') throw new Error(`${label}: wrong active tool h2 ${JSON.stringify(facts.toolHeadings)}`);
    }
    if (JSON.stringify(facts.navigation) !== JSON.stringify(RAIL_LABELS)) throw new Error(`${label}: A3 global/context navigation differs ${JSON.stringify(facts.navigation)}`);
    // AT MOST ONE CURRENT MARKER PER NAV LANDMARK. The rail and the Device tab strip each name a
    // location in their own group, and at a phone width an off-canvas drawer keeps its marker while
    // the bottom bar carries another. A landmark with two is the failure; a document with two is not.
    for (const nav of facts.navs) {
      if (nav.current.length > 1) throw new Error(`${label}: nav ${JSON.stringify(nav.label)} carries ${nav.current.length} aria-current markers`);
    }
    if (!facts.navs.some((nav) => nav.current.length === 1)) throw new Error(`${label}: no nav landmark carries aria-current="page"`);
    if (cssZoom === 1 && !forcedColors) {
      const phone = facts.viewport < 640;
      const railNav = facts.navs.find((nav) => nav.label === 'Destinations');
      const phoneNav = facts.navs.find((nav) => nav.label === 'Primary tabs');
      const deviceNav = facts.navs.find((nav) => nav.label === 'Machine sections');
      if (phone) {
        // The rail is an off-canvas drawer here; the five-item bottom bar is the destination nav.
        if (railNav?.onScreen) throw new Error(`${label}: the rail is on screen beside the phone tab bar`);
        if (!phoneNav || phoneNav.destinations.length !== PHONE_LABELS.length) throw new Error(`${label}: phone bar is not the contract's ${PHONE_LABELS.length} primary destinations ${JSON.stringify(phoneNav)}`);
        if (JSON.stringify(facts.phoneBar.map((entry) => entry.label)) !== JSON.stringify(PHONE_LABELS)) throw new Error(`${label}: phone bar labels differ ${JSON.stringify(facts.phoneBar)}`);
      } else {
        if (!railNav || !railNav.onScreen || railNav.destinations.length !== RAIL_LABELS.length) throw new Error(`${label}: rail is not the contract's ${RAIL_LABELS.length} destinations ${JSON.stringify(railNav)}`);
        if (phoneNav) throw new Error(`${label}: phone tab bar is rendered above 640`);
      }
      const isDeviceTab = !!facts.destination?.id.startsWith('device/');
      if (isDeviceTab && (!deviceNav || deviceNav.destinations.length !== DEVICE_TAB_COUNT || deviceNav.current.length !== 1)) throw new Error(`${label}: Device tab strip differs ${JSON.stringify(deviceNav)}`);
      if (!isDeviceTab && deviceNav?.onScreen) throw new Error(`${label}: Device tab strip is on screen outside Device ${JSON.stringify(deviceNav)}`);
      // One destination control per visible group. When the phone drawer is open the rail repeats
      // the bottom bar's five on purpose (the deletion lane removes that group); skip the check then.
      if (!phone || !railNav?.onScreen) {
        const ids = facts.navs.filter((nav) => nav.onScreen).flatMap((nav) => nav.destinations);
        if (new Set(ids).size !== ids.length) throw new Error(`${label}: a destination is rendered in two visible nav groups ${JSON.stringify(ids)}`);
      }
    }
    if (cssZoom === 1) {
      const phone = facts.viewport < 640;
      if (phone ? facts.rail !== null || !facts.navigationToggle : !facts.rail || facts.navigationToggle || facts.main.left < facts.rail.right - 1 || Math.abs(facts.rail.width - (facts.viewport <= 1100 ? 72 : 232)) > 1) throw new Error(`${label}: wrong sidebar/drawer geometry ${JSON.stringify({ rail: facts.rail, main: facts.main, toggle: facts.navigationToggle })}`);
    }
    for (const frame of facts.frames) {
      const expected = Math.min(frame.parentWidth, density === 'overview' ? 1440 : Infinity);
      if (Math.abs(frame.width - expected) > 1 || (density === 'workspace' && frame.maxWidth !== 'none')) throw new Error(`${label}: page does not use its A3 available width ${JSON.stringify(frame)}`);
    }
  }
  if (!await first.evaluate((node) => node === document.activeElement && node.matches(':focus-visible'))) throw new Error(`${label}: intended native focus target did not acquire keyboard focus`);
  const focusRead = await withAuthorPaintScope(page, (authorPaintScope) => page.evaluate(({ authorPaintScope } = {}) => {
    const el = document.activeElement, cs = getComputedStyle(el);
    if (!el.matches('button:enabled, input:not([disabled]):not([type="checkbox"]), summary')) throw new Error('Focus paint sampler did not retain a native control');
    const colorCanvas = new OffscreenCanvas(1, 1).getContext('2d', { willReadFrequently: true });
    const rgba = (value) => {
      // A rejected assignment retains fillStyle. Two different sentinels distinguish rejection
      // from a valid colour that happens to equal either sentinel.
      colorCanvas.fillStyle = '#010203';
      colorCanvas.fillStyle = value;
      const first = colorCanvas.fillStyle;
      colorCanvas.fillStyle = '#fefdfc';
      colorCanvas.fillStyle = value;
      const normalized = colorCanvas.fillStyle;
      if (first !== normalized) throw new Error(`contrast: invalid paint color ${value}`);
      // Read RGB opaquely so unpremultiplying an 8-bit alpha channel cannot distort the colour.
      let alpha = 1, opaque = normalized;
      const commaAlpha = /^rgba\(.+,\s*([\d.eE+-]+)(%?)\)$/.exec(normalized);
      const slashAlpha = /\/\s*([\d.eE+-]+)(%?)\s*\)$/.exec(normalized);
      if (commaAlpha || slashAlpha) {
        const match = commaAlpha || slashAlpha;
        alpha = Number(match[1]) / (match[2] === '%' ? 100 : 1);
        opaque = commaAlpha ? normalized.replace(/,[^,]+\)$/, ', 1)') : normalized.replace(/\/[^/]+\)$/, '/ 1)');
      }
      if (!Number.isFinite(alpha) || alpha < 0 || alpha > 1) throw new Error(`contrast: invalid paint color alpha ${value}`);
      colorCanvas.clearRect(0, 0, 1, 1);
      colorCanvas.fillStyle = opaque;
      colorCanvas.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = colorCanvas.getImageData(0, 0, 1, 1).data;
      if (a !== 255) throw new Error(`contrast: invalid paint color serialization ${value}`);
      return { r, g, b, a: alpha };
    };
    const clear = { r: 0, g: 0, b: 0, a: 0 };
    const over = (front, back) => {
      const a = front.a + back.a * (1 - front.a);
      const channel = (key) => a === 0 ? 0 : (front[key] * front.a + back[key] * back.a * (1 - front.a)) / a;
      return { r: channel('r'), g: channel('g'), b: channel('b'), a };
    };
    const paints = new WeakMap();
    // Only a globally proved absence of authored fill/all declarations can establish this UA mapping.
    let forcedFillProvenance = null;
    const proveDefaultTextFillProvenance = () => {
      if (forcedFillProvenance === true) return;
      const sheets = new Set(), roots = new Set(), animations = new Set();
      const reject = (reason) => { throw new Error(`contrast: unsupported paint text-fill provenance ${reason}`); };
      const inspectStyle = (declaration) => {
        if (!declaration || typeof declaration.getPropertyValue !== 'function') reject('unreadable declaration');
        if (declaration.getPropertyValue('-webkit-text-fill-color').trim() || declaration.getPropertyValue('all').trim()) reject('authored fill/all declaration');
      };
      const inspectRules = (rules) => {
        if (!rules) reject('unreadable rule list');
        for (const rule of rules) {
          if ('style' in rule && rule.style) inspectStyle(rule.style);
          if (rule.type === CSSRule.IMPORT_RULE) {
            if (!rule.styleSheet) reject('unresolved import');
            inspectSheet(rule.styleSheet);
          }
          if ('cssRules' in rule) inspectRules(rule.cssRules);
        }
      };
      const inspectSheet = (sheet) => {
        if (!sheet) reject('unresolved stylesheet');
        if (sheets.has(sheet)) return;
        sheets.add(sheet);
        try { inspectRules(sheet.cssRules); }
        catch (error) {
          if (error instanceof Error && error.message.startsWith('contrast: unsupported paint')) throw error;
          reject('inaccessible stylesheet');
        }
      };
      const inspectAnimations = (root) => {
        if (typeof root.getAnimations !== 'function') reject('unreadable animation scope');
        let list;
        try { list = root.getAnimations(); }
        catch { reject('inaccessible animations'); }
        if (!Array.isArray(list)) reject('unknown animation list');
        for (const animation of list) {
          if (animations.has(animation)) continue;
          animations.add(animation);
          let frames;
          try {
            if (animation.effect === null) continue;
            if (!animation.effect || typeof animation.effect.getKeyframes !== 'function') reject('unknown animation effect');
            frames = animation.effect.getKeyframes();
          } catch (error) {
            if (error instanceof Error && error.message.startsWith('contrast: unsupported paint')) throw error;
            reject('unreadable animation keyframes');
          }
          if (!Array.isArray(frames)) reject('unknown animation keyframes');
          for (const frame of frames) {
            if (!frame || typeof frame !== 'object' || Array.isArray(frame)) reject('unreadable animation frame');
            if (Object.keys(frame).some((key) => ['webkittextfillcolor', 'all'].includes(key.replace(/-/g, '').toLowerCase()))) reject('authored animation fill/all declaration');
          }
        }
      };
      const inspectRoot = (root) => {
        if (roots.has(root)) return;
        roots.add(root);
        inspectAnimations(root);
        if (root.styleSheets) for (const sheet of root.styleSheets) inspectSheet(sheet);
        if (root.adoptedStyleSheets) for (const sheet of root.adoptedStyleSheets) inspectSheet(sheet);
        for (const node of root.querySelectorAll('*')) {
          if (node.hasAttribute('style')) inspectStyle(node.style);
          if (node.matches('style, link[rel~="stylesheet"]')) {
            if (!node.sheet) reject('unresolved owner stylesheet');
            inspectSheet(node.sheet);
          }
          if (node.shadowRoot) inspectRoot(node.shadowRoot);
          else if (node instanceof HTMLElement && node.localName.includes('-')) reject('uninspectable custom-element scope');
        }
      };
      inspectRoot(document);
      forcedFillProvenance = true; // Cache only within this synchronous sampler invocation.
    };
    const provenForcedCurrentColor = (node, cs) => {
      if (!matchMedia('(forced-colors: active)').matches || cs.forcedColorAdjust !== 'auto' || typeof node.computedStyleMap !== 'function') return false;
      let typedColor, typedFill;
      try {
        const typed = node.computedStyleMap();
        typedColor = typed.get('color')?.toString();
        typedFill = typed.get('-webkit-text-fill-color')?.toString();
      } catch { throw new Error('contrast: unsupported paint unavailable typed text-fill provenance'); }
      if (!typedColor || typedColor !== typedFill) return false;
      const scope = typeof authorPaintScope === 'undefined' ? null : authorPaintScope;
      if (!scope || scope.version !== 1 || scope.method !== 'cdp-pierced-dom' || !Number.isSafeInteger(scope.sequence) || scope.sequence <= 0 || scope.documentRoot !== document.documentElement) throw new Error('contrast: unsupported paint text-fill provenance author scope missing or stale live document');
      proveDefaultTextFillProvenance();
      return true;
    };
    // Bounded shadow non-effect proof, not a colour/selector waiver. Unknown or intersecting paint fails.
    const shadowTokens = (value, commas) => {
      const out = []; let depth = 0, token = '';
      for (const char of value) {
        if (char === '(') depth += 1;
        if (char === ')') { depth -= 1; if (depth < 0) throw new Error('contrast: malformed shadow parentheses'); }
        if (depth === 0 && (commas ? char === ',' : /\s/.test(char))) {
          if (token.trim()) out.push(token.trim()); token = '';
        } else token += char;
      }
      if (depth !== 0) throw new Error('contrast: malformed shadow parentheses');
      if (token.trim()) out.push(token.trim());
      return out;
    };
    const cssPixels = (value) => {
      if (!/^[+-]?(?:\d+\.?\d*|\.\d+)px$/.test(value) && !/^[+-]?0(?:\.0+)?$/.test(value)) throw new Error(`contrast: unsupported shadow length ${value}`);
      const number = parseFloat(value);
      if (!Number.isFinite(number)) throw new Error('contrast: nonfinite shadow geometry');
      return number;
    };
    const parsedShadows = new Map();
    const parseShadows = (value) => {
      if (parsedShadows.has(value)) return parsedShadows.get(value);
      const shadows = shadowTokens(value, true).map((part) => {
        const lengths = []; let inset = false, color = null;
        for (const token of shadowTokens(part, false)) {
          if (token === 'inset') { if (inset) throw new Error('contrast: repeated inset'); inset = true; }
          else if (/^[+-]?(?:\d+\.?\d*|\.\d+)(?:px)?$/.test(token)) lengths.push(cssPixels(token));
          else { if (color !== null) throw new Error(`contrast: unsupported shadow syntax ${part}`); color = rgba(token); }
        }
        if (color === null || lengths.length < 2 || lengths.length > 4 || (lengths[2] ?? 0) < 0) throw new Error(`contrast: unsupported shadow syntax ${part}`);
        return { inset, x: lengths[0], y: lengths[1], blur: lengths[2] ?? 0, spread: lengths[3] ?? 0, color };
      });
      if (!shadows.length) throw new Error('contrast: empty shadow syntax');
      parsedShadows.set(value, shadows); return shadows;
    };
    // Bounded single inset-bottom shadow: exactly one hard inset bottom-edge shadow
    // (x=0, y<0, blur=0, spread=0, opaque colour). compositePixels adds its colour as an
    // extra background candidate held to the same thresholds; not a whole-node waiver.
    // Approximation (registered, stricter side): ancestor shadow colours merge into ONE
    // candidate (an opaque colour occludes farther ancestors, so effectively the nearest
    // shadow ancestor wins) and the whole element must pass against every candidate
    // (min ratio), rather than a regional bottom-strip split.
    const singleInsetBottomShadow = (value) => {
      let shadows;
      try { shadows = parseShadows(value); } catch { return null; }
      if (shadows.length !== 1) return null;
      const [shadow] = shadows;
      return shadow.inset && shadow.x === 0 && shadow.y < 0 && shadow.blur === 0 && shadow.spread === 0 && shadow.color?.a === 1 ? shadow.color : null;
    };
    const diagnosticRect = (value) => Object.fromEntries(['left', 'top', 'right', 'bottom', 'width', 'height'].map((key) => [key, Number.isFinite(value[key]) ? value[key] : String(value[key])]));
    const diagnosticNode = (node) => {
      if (!node) return null;
      const cs = getComputedStyle(node);
      return { tag: node.tagName, id: node.id, class: node.getAttribute('class'), type: node.getAttribute('type'),
        box: diagnosticRect(node.getBoundingClientRect()), padding: ['Top', 'Right', 'Bottom', 'Left'].map((side) => cs[`padding${side}`]),
        border: ['Top', 'Right', 'Bottom', 'Left'].map((side) => ({ width: cs[`border${side}Width`], style: cs[`border${side}Style`] })),
        zoom: cs.zoom, opacity: cs.opacity, position: cs.position, overflowX: cs.overflowX, overflowY: cs.overflowY };
    };
    const paintDiagnostic = (node, kind, extra = {}) => ({ measuredNode: diagnosticNode(node), kind,
      root: diagnosticNode(node?.closest('[role="dialog"], main, .login-wrap')),
      activeDialogs: [...document.querySelectorAll('[role="dialog"]')].filter((dialog) => dialog.getClientRects().length > 0).map(diagnosticNode), ...extra });
    const rectValue = (value, node = null, kind = null, stage = 'region') => {
      const rect = { left: value.left, top: value.top, right: value.right, bottom: value.bottom };
      if (Object.values(rect).some((number) => !Number.isFinite(number)) || rect.right <= rect.left || rect.bottom <= rect.top) throw new Error(`contrast: unsupported empty/nonfinite shadow region ${JSON.stringify(paintDiagnostic(node, kind, { stage, region: diagnosticRect(value) }))}`);
      return rect;
    };
    const expandRect = (rect, amount) => ({ left: rect.left - amount, top: rect.top - amount, right: rect.right + amount, bottom: rect.bottom + amount });
    const intersectsRect = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
    const shadowZoom = (node) => {
      let scale = 1;
      for (let current = node; current; current = current.parentElement) {
        const cs = getComputedStyle(current);
        for (const property of ['transform', 'translate', 'rotate', 'scale', 'perspective']) if (cs[property] && cs[property] !== 'none') throw new Error(`contrast: unsupported shadow geometry ${property}=${cs[property]} ${JSON.stringify(paintDiagnostic(node, 'geometry', { geometryOwner: diagnosticNode(current) }))}`);
        const value = cs.zoom || '1', zoom = value === 'normal' ? 1 : /^\d+(?:\.\d+)?$/.test(value) ? Number(value) : NaN;
        if (!Number.isFinite(zoom) || zoom <= 0) throw new Error(`contrast: unsupported shadow zoom ${value} ${JSON.stringify(paintDiagnostic(node, 'geometry', { geometryOwner: diagnosticNode(current) }))}`);
        scale *= zoom;
      }
      if (!Number.isFinite(scale) || scale <= 0) throw new Error(`contrast: nonfinite effective shadow zoom ${JSON.stringify(paintDiagnostic(node, 'geometry'))}`);
      return scale;
    };
    const normalizeRadii = (box, radii) => {
      const width = box.right - box.left, height = box.bottom - box.top;
      const ratios = [1];
      for (const [size, sum] of [[width, radii[0].x + radii[1].x], [width, radii[3].x + radii[2].x], [height, radii[0].y + radii[3].y], [height, radii[1].y + radii[2].y]]) if (sum > 0) ratios.push(size / sum);
      const factor = Math.min(...ratios);
      return radii.map((radius) => ({ x: radius.x * factor, y: radius.y * factor }));
    };
    const radiusValue = (value, size, zoom) => {
      if (/^(?:\d+\.?\d*|\.\d+)%$/.test(value)) return Number(value.slice(0, -1)) * size / 100;
      const number = cssPixels(value) * zoom;
      if (number < 0) throw new Error('contrast: negative shadow radius');
      return number;
    };
    const roundedContains = (shape, rect) => {
      const box = shape.box;
      if (rect.left < box.left || rect.right > box.right || rect.top < box.top || rect.bottom > box.bottom) return false;
      const corners = [[box.left, box.top, 1, 1], [box.right, box.top, -1, 1], [box.right, box.bottom, -1, -1], [box.left, box.bottom, 1, -1]];
      return [[rect.left, rect.top], [rect.right, rect.top], [rect.right, rect.bottom], [rect.left, rect.bottom]].every(([x, y]) => corners.every(([edgeX, edgeY, sx, sy], index) => {
        const radius = shape.radii[index];
        if (radius.x === 0 || radius.y === 0) return true;
        const dx = (x - edgeX) * sx, dy = (y - edgeY) * sy;
        if (dx >= radius.x || dy >= radius.y) return true;
        return ((dx - radius.x) / radius.x) ** 2 + ((dy - radius.y) / radius.y) ** 2 <= 1;
      }));
    };
    const shadowShapes = new WeakMap();
    const shadowShape = (node) => {
      if (shadowShapes.has(node)) return shadowShapes.get(node);
      if (node === document.documentElement || node === document.body || node.getClientRects().length !== 1) throw new Error('contrast: unsupported root/fragmented shadow owner');
      const cs = getComputedStyle(node), zoom = shadowZoom(node), box = rectValue(node.getBoundingClientRect(), node, 'shadow owner', 'border box');
      if (cs.borderImageSource && cs.borderImageSource !== 'none') throw new Error('contrast: unsupported shadow border image');
      const radii = normalizeRadii(box, ['borderTopLeftRadius', 'borderTopRightRadius', 'borderBottomRightRadius', 'borderBottomLeftRadius'].map((property) => {
        const pair = cs[property].trim().split(/\s+/);
        if (pair.length < 1 || pair.length > 2) throw new Error('contrast: unsupported shadow radius syntax');
        return { x: radiusValue(pair[0], box.right - box.left, zoom), y: radiusValue(pair[1] ?? pair[0], box.bottom - box.top, zoom) };
      }));
      const border = ['borderLeftWidth', 'borderTopWidth', 'borderRightWidth', 'borderBottomWidth'].map((property) => {
        const number = cssPixels(cs[property]) * zoom;
        if (number < 0) throw new Error('contrast: negative shadow border width');
        return number;
      });
      const padding = rectValue({ left: box.left + border[0], top: box.top + border[1], right: box.right - border[2], bottom: box.bottom - border[3] }, node, 'shadow owner', 'padding box');
      const paddingRadii = normalizeRadii(padding, radii.map((radius, index) => ({ x: Math.max(0, radius.x - border[index === 0 || index === 3 ? 0 : 2]), y: Math.max(0, radius.y - border[index < 2 ? 1 : 3]) })));
      const value = { cs, zoom, outer: { box, radii }, padding: { box: padding, radii: paddingRadii } };
      shadowShapes.set(node, value); return value;
    };
    const intersectPaintRect = (a, b) => {
      const value = { left: Math.max(a.left, b.left), top: Math.max(a.top, b.top), right: Math.min(a.right, b.right), bottom: Math.min(a.bottom, b.bottom) };
      return value.right > value.left && value.bottom > value.top ? value : null;
    };
    const clipPaintRegions = (node, regions, kind) => {
      let clipped = regions.map((region) => intersectPaintRect(region, { left: 0, top: 0, right: innerWidth, bottom: innerHeight })).filter(Boolean);
      const original = regions;
      const clipOwners = [{ owner: { tag: 'viewport' }, rect: { left: 0, top: 0, right: innerWidth, bottom: innerHeight } }];
      for (let current = node; current && current !== document.documentElement; current = current.parentElement) {
        const cs = getComputedStyle(current);
        // Legacy clip applies to positioned boxes. A resolved empty rectangle has no painted area.
        // Keep the text's AA style record; do not recognize a class name or drop the node.
        if (cs.clip && cs.clip !== 'auto' && ['absolute', 'fixed'].includes(cs.position)) {
          const match = /^rect\(([^()]+)\)$/.exec(cs.clip);
          if (!match) throw new Error('contrast: unsupported legacy clip geometry');
          const values = match[1].includes(',') ? match[1].split(',').map((value) => value.trim()) : match[1].trim().split(/\s+/);
          if (values.length !== 4) throw new Error('contrast: unsupported legacy clip rectangle');
          const [top, right, bottom, left] = values.map(cssPixels);
          clipOwners.push({ owner: diagnosticNode(current), legacyClip: cs.clip });
          if (right <= left || bottom <= top) clipped = [];
          else throw new Error('contrast: unsupported nonempty legacy clip rectangle');
        }
        if (cs.clipPath && cs.clipPath !== 'none') throw new Error('contrast: unsupported clipping path');
        let clipX = ['hidden', 'clip', 'auto', 'scroll'].includes(cs.overflowX), clipY = ['hidden', 'clip', 'auto', 'scroll'].includes(cs.overflowY);
        if (current === document.body) {
          const htmlStyle = getComputedStyle(document.documentElement);
          if (htmlStyle.overflowX === 'visible') clipX = false; // Body overflow propagates to the already-intersected viewport.
          if (htmlStyle.overflowY === 'visible') clipY = false;
        }
        // Overflow clips descendants, not an element's own control boundary or focus outline.
        if (current === node && kind !== 'text') { clipX = false; clipY = false; }
        if (!clipX && !clipY) continue;
        // Chromium 159 UA-defaults <img> to `overflow-clip-margin: content-box`, a zero-length
        // visual-box offset that is geometrically identical to the initial `0px`. Accept only
        // that zero case; a nonzero margin or a different box can change the painted clip region.
        if (cs.overflowClipMargin && !cs.overflowClipMargin.split(/\s+/).every((token) => token === 'content-box' || /^0(?:\.0+)?(?:px)?$/.test(token))) throw new Error('contrast: unsupported clipping geometry');
        if (!['block', 'flow-root', 'flex', 'grid', 'inline-block', 'inline-flex', 'inline-grid', 'list-item'].includes(cs.display)) throw new Error(`contrast: unsupported overflow clipping box ${cs.display}`);
        // A fixed/absolute descendant can escape an overflow ancestor that is outside its containing block.
        // Ignoring an uncertain clip keeps the possible painted region larger; it cannot waive a shadow.
        let escaped = false;
        for (let child = node; child && child !== current; child = child.parentElement) {
          const childStyle = getComputedStyle(child);
          if (childStyle.position === 'fixed') { escaped = true; break; }
          if (childStyle.position === 'absolute') {
            let containing = child.parentElement;
            while (containing && getComputedStyle(containing).position === 'static') {
              if (getComputedStyle(containing).contain && getComputedStyle(containing).contain !== 'none') throw new Error('contrast: unsupported clipping containing block');
              containing = containing.parentElement;
            }
            if (!containing || !(containing === current || current.contains(containing))) { escaped = true; break; }
          }
        }
        if (escaped) continue;
        const box = current.getBoundingClientRect(), zoom = shadowZoom(current);
        const border = ['borderLeftWidth', 'borderTopWidth', 'borderRightWidth', 'borderBottomWidth'].map((property) => cssPixels(cs[property]) * zoom);
        // The padding box conservatively includes any scrollbar area: this over-approximates possible text paint.
        const clip = { left: clipX ? box.left + border[0] : -Infinity, right: clipX ? box.right - border[2] : Infinity,
          top: clipY ? box.top + border[1] : -Infinity, bottom: clipY ? box.bottom - border[3] : Infinity };
        clipOwners.push({ owner: diagnosticNode(current), rect: diagnosticRect(clip) });
        clipped = clipped.map((region) => intersectPaintRect(region, clip)).filter(Boolean);
      }
      if (kind !== 'text') {
        // A control boundary or focus ring must remain complete; do not crop a negative case into a pass.
        if (clipped.length !== original.length || clipped.some((region, index) => Object.keys(region).some((key) => region[key] !== original[index][key]))) throw new Error(`contrast: clipped ${kind} paint region ${JSON.stringify(paintDiagnostic(node, kind, { original, clipped, clipOwners }))}`);
        return original;
      }
      return clipped;
    };
    const measuredShadowRegions = (node, kind) => {
      const cs = getComputedStyle(node), zoom = shadowZoom(node);
      const rawBox = node.getBoundingClientRect();
      // A text node flexed/clipped to zero area paints nothing: there is no shadow region to
      // prove, and the range-rects filter below already treats zero rects as absent. Only a
      // zero-area TEXT node skips; controls/focus on an empty box stay hard errors.
      if (kind === 'text' && Object.values(rawBox.toJSON()).every(Number.isFinite) && (rawBox.right <= rawBox.left || rawBox.bottom <= rawBox.top)) return [];
      const box = rectValue(rawBox, node, kind, 'measured border box');
      let regions;
      if (kind === 'focus') {
        const width = cssPixels(cs.outlineWidth) * zoom, offset = cssPixels(cs.outlineOffset) * zoom;
        if (cs.outlineStyle !== 'solid' || width <= 0 || offset < 0) throw new Error('contrast: unsupported focus shadow region');
        const inner = expandRect(box, offset), outer = expandRect(inner, width);
        regions = [
          { left: outer.left, top: outer.top, right: outer.right, bottom: inner.top },
          { left: outer.left, top: inner.bottom, right: outer.right, bottom: outer.bottom },
          { left: outer.left, top: inner.top, right: inner.left, bottom: inner.bottom },
          { left: inner.right, top: inner.top, right: outer.right, bottom: inner.bottom }
        ];
      } else if (kind === 'control') {
        // Include the boundary's adjacent background; an outer shadow on this control cannot be waived.
        regions = [expandRect(box, 1)];
      } else if (kind === 'text') {
        if (node.matches('input, select, textarea')) {
          const inset = ['Left', 'Top', 'Right', 'Bottom'].map((side) => (cssPixels(cs[`border${side}Width`]) + cssPixels(cs[`padding${side}`])) * zoom);
          regions = [rectValue({ left: box.left + inset[0], top: box.top + inset[1], right: box.right - inset[2], bottom: box.bottom - inset[3] }, node, kind, 'inset text box')];
        } else {
          const range = document.createRange(); range.selectNodeContents(node);
          regions = [...range.getClientRects()].filter((rect) => rect.width > 0 && rect.height > 0).map((rect) => rectValue(rect, node, kind, 'text range'));
          if (!regions.length) throw new Error(`contrast: unsupported empty text shadow region ${JSON.stringify(paintDiagnostic(node, kind, { stage: 'text range', regions }))}`);
        }
      } else throw new Error(`contrast: unsupported shadow measurement kind ${kind}`);
      // A physical-pixel guard covers antialiasing at curved/hard edges and strict boundary contact.
      return clipPaintRegions(node, regions.map((rect) => expandRect(rectValue(rect, node, kind, 'guarded region'), 1)), kind);
    };
    const proveShadowNonEffect = (node, own, regions, measuredNode, kind) => {
      const shape = shadowShape(node);
      for (const shadow of parseShadows(own.shadow)) {
        if (!shadow.inset) {
          if (own.bg.a !== 1 || shape.cs.backgroundClip !== 'border-box' || !regions.every((region) => roundedContains(shape.outer, region))) throw new Error(`contrast: unsupported overlapping outer shadow on ${node.tagName}.${node.className} ${JSON.stringify(paintDiagnostic(measuredNode, kind, { regions, shadowOwner: diagnosticNode(node), shape: { outer: shape.outer, padding: shape.padding }, shadow: own.shadow, opacity: own.opacity, background: own.bg }))}`);
        } else {
          // Only a parsed hard axis marker has a bounded hole model. Blur/spread/mixed offsets stay unsupported.
          if (shadow.blur !== 0 || shadow.spread !== 0 || (shadow.x !== 0 && shadow.y !== 0)) throw new Error('contrast: unsupported inset shadow geometry');
          const x = shadow.x * shape.zoom, y = shadow.y * shape.zoom;
          const hole = { box: { left: shape.padding.box.left + x, top: shape.padding.box.top + y, right: shape.padding.box.right + x, bottom: shape.padding.box.bottom + y }, radii: shape.padding.radii };
          if (!regions.every((region) => !intersectsRect(region, shape.padding.box) || roundedContains(hole, region)) && !singleInsetBottomShadow(own.shadow)) throw new Error(`contrast: unsupported overlapping inset shadow on ${node.tagName}.${node.className}`);
        }
      }
    };
    const paint = (node) => {
      if (paints.has(node)) return paints.get(node);
      const cs = getComputedStyle(node);
      // These paints cannot be inferred from solid ancestral colours. A diagnostic is a failure,
      // never an omitted node or an invented opaque background.
      for (const [property, ordinary] of [['backgroundImage', 'none'], ['filter', 'none'], ['backdropFilter', 'none'],
        ['mixBlendMode', 'normal'], ['backgroundBlendMode', 'normal'], ['maskImage', 'none'],
        ['textShadow', 'none']]) {
        const value = cs[property];
        if (value && value !== ordinary) throw new Error(`contrast: unsupported paint ${property}=${value} on ${node.tagName}.${node.className}`);
      }
      if (cs.backgroundClip.includes('text')) throw new Error('contrast: unsupported paint backgroundClip=text');
      if (cs.webkitTextFillColor && cs.webkitTextFillColor !== cs.color && !provenForcedCurrentColor(node, cs)) throw new Error(`contrast: unsupported paint webkitTextFillColor=${cs.webkitTextFillColor}`);
      const opacity = Number(cs.opacity);
      if (!Number.isFinite(opacity) || opacity < 0 || opacity > 1) throw new Error(`contrast: unsupported paint opacity=${cs.opacity}`);
      const shadow = cs.boxShadow || 'none';
      const value = { bg: rgba(cs.backgroundColor), opacity, shadow, shadowBg: shadow !== 'none' ? singleInsetBottomShadow(shadow) : null };
      paints.set(node, value);
      return value;
    };
    const compositePixels = (node, foreground, outside = false, kind = 'text') => {
      const html = document.documentElement, body = document.body;
      // The root background (or propagated body background) paints the canvas, outside the
      // element opacity groups. Do not paint it a second time as a child-layer background.
      const htmlPaint = paint(html), bodyPaint = paint(body);
      if (htmlPaint.shadow !== 'none' || bodyPaint.shadow !== 'none') throw new Error('contrast: unsupported root canvas shadow');
      const propagated = htmlPaint.bg.a === 0;
      const canvas = over(propagated ? bodyPaint.bg : htmlPaint.bg, { r: 255, g: 255, b: 255, a: 1 });
      let front = foreground, back = clear, shadowBack = clear, hasShadow = false, regions = null;
      for (let current = node; current; current = current.parentElement) {
        const own = paint(current);
        if (own.shadow !== 'none') { regions ??= measuredShadowRegions(node, kind); proveShadowNonEffect(current, own, regions, node, kind); }
        const excluded = (outside && current === node) || current === html || (propagated && current === body);
        const bg = excluded ? clear : own.bg;
        const shadowContribution = !excluded && own.shadowBg ? over(own.shadowBg, own.bg) : bg;
        if (!excluded && own.shadowBg) hasShadow = true;
        front = over(front, bg);
        back = over(back, bg);
        shadowBack = over(shadowBack, shadowContribution);
        // CSS opacity is applied to the composited group, including its own background, before
        // that group is placed over its parent's background.
        front = { ...front, a: front.a * own.opacity };
        back = { ...back, a: back.a * own.opacity };
        shadowBack = { ...shadowBack, a: shadowBack.a * own.opacity };
      }
      const finish = (pixel) => {
        const result = over(pixel, canvas);
        return { r: Math.round(result.r), g: Math.round(result.g), b: Math.round(result.b), a: 1 };
      };
      const background = finish(back);
      return { foreground: finish(front), background, backgrounds: hasShadow ? [background, finish(shadowBack)] : [background] };
    };
    const lum = (c) => [c.r, c.g, c.b].map((v) => v / 255).map((v) => v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4).reduce((sum, v, i) => sum + v * [.2126, .7152, .0722][i], 0);
    const contrast = (a, b) => (Math.max(lum(a), lum(b)) + .05) / (Math.min(lum(a), lum(b)) + .05);
    if (parseFloat(cs.outlineOffset) < 0) throw new Error(`contrast: unsupported paint negative outlineOffset=${cs.outlineOffset}`);
    const pixels = compositePixels(el, rgba(cs.outlineColor), true, 'focus');
    return { name: el.getAttribute('aria-label') || el.textContent.trim().slice(0, 40), visible: el.matches(':focus-visible'), width: cs.outlineWidth, style: cs.outlineStyle, color: cs.outlineColor, contrast: Math.min(...pixels.backgrounds.map((background) => contrast(pixels.foreground, background))) };
  }, { authorPaintScope }));
  facts.focus = focusRead.value;
  facts.authorPaintScope = { text: textPaintScope, focus: focusRead.evidence };
  if (!facts.focus.visible || facts.focus.width !== '2px' || facts.focus.style !== 'solid' || facts.focus.contrast < 3) throw new Error(`${label}: missing 2px keyboard focus ${JSON.stringify(facts.focus)}`);
  rendered.push({ label, ...facts });
  await page.screenshot({ path: path.join(OUT, `a3-${label}.png`) });
  step(`A3 LIGHT ${label}: ${facts.textNodes} text nodes, ${facts.controls} controls, ${density}, ${facts.forcedColors ? 'forced colors' : 'canonical palette'}, CSS zoom ${facts.cssZoom}`);
}

try {
  // C6: the cross-layer contract is read once from the canonical on-disk fixture before any leg.
  // A missing fixture is a real gate FAIL (caught below), never a silently skipped assertion.
  const c6 = JSON.parse(readFileSync(
    path.resolve(WEB, '../../../.superpowers/sdd/round36-release/c6-contract-fixture.json'), 'utf8'
  ));
  // **THE BOOT READ MUST BE AN HONEST 404, AND THE SIGN-IN MUST SURVIVE IT** (C3-7; P0 2.0.50).
  // Register for the response before navigating: the page asks `/entry/identity?nonce=…` as it
  // boots. A 404 is the page's `not-entry-origin`; anything page-shaped (the console fallback's
  // 303 to `/#entry/identity`) reaches the browser as 200 HTML, becomes `entry_identity_invalid`,
  // and `main.tsx` replaces the whole App with the identity warning — so the assertion below
  // names the actual break instead of leaving a bare "heading never appeared" timeout.
  //
  // R1: this was the gate's most fragile wait (7 of 16 timeouts, 4 of them uncaught crashes with no
  // rendered.json). Every `/entry/identity` response is recorded as it happens (when, what status);
  // each wait's rejection handler is attached the moment it is created, so a navigation that outlives
  // the timeout can never become an unhandled rejection; and a timed-out first load is retried once
  // with a fresh `page.reload()` before the gate fails with what actually happened.
  const entryIdentityResponses = [];
  page.on('response', (response) => {
    try {
      if (new URL(response.url()).pathname === '/entry/identity') {
        entryIdentityResponses.push({ at: new Date().toISOString(), ms: Date.now(), status: response.status() });
      }
    } catch {
      /* a malformed URL is not an entry identity read */
    }
  });
  const seenEntryIdentityResponses = () =>
    entryIdentityResponses.length === 0
      ? 'none'
      : entryIdentityResponses.map((entry) => `${entry.at} → HTTP ${entry.status}`).join('; ');
  const bootEntryIdentity = async (navigate) => {
    // Attach the rejection handler at creation: if the navigation outlives the wait, the rejected
    // promise is consumed here and cannot surface as an uncaught unhandledRejection.
    const read = page
      .waitForResponse((response) => new URL(response.url()).pathname === '/entry/identity', {
        timeout: waitBudget(BOOT_IDENTITY_TIMEOUT_MS)
      })
      .then(
        (response) => ({ response }),
        (error) => ({ error })
      );
    try {
      await navigate();
    } catch (error) {
      return { error: `navigation failed: ${error?.message ?? error}` };
    }
    const outcome = await read;
    return outcome.response
      ? outcome
      : { error: `/entry/identity wait failed: ${outcome.error?.message ?? outcome.error}` };
  };
  let entryIdentityAnswer;
  const firstBoot = await bootEntryIdentity(() =>
    page.goto(base + '/', { waitUntil: 'domcontentloaded', timeout: waitBudget(30_000) })
  );
  if (firstBoot.response) {
    entryIdentityAnswer = firstBoot.response;
  } else {
    console.log(
      `browser-gate: the first boot did not answer /entry/identity (${firstBoot.error}); reloading once ` +
        `[responses seen: ${seenEntryIdentityResponses()}]`
    );
    const retryBoot = await bootEntryIdentity(() =>
      page.reload({ waitUntil: 'domcontentloaded', timeout: waitBudget(30_000) })
    );
    if (!retryBoot.response) {
      throw new Error(
        `the console page never answered /entry/identity within ${waitBudget(BOOT_IDENTITY_TIMEOUT_MS)} ms: ` +
          `first attempt (${firstBoot.error}); retry after page.reload() (${retryBoot.error}); ` +
          `/entry/identity responses seen: ${seenEntryIdentityResponses()}`
      );
    }
    entryIdentityAnswer = retryBoot.response;
    console.log(
      `browser-gate: the reload answered /entry/identity ${entryIdentityAnswer.status()} ` +
        `[responses seen: ${seenEntryIdentityResponses()}]`
    );
  }
  const entryIdentityUrl = new URL(entryIdentityAnswer.url());
  if (entryIdentityAnswer.status() !== 404) {
    throw new Error(
      `/entry/identity answered ${entryIdentityAnswer.status()} (${entryIdentityUrl.pathname}); the console has no ` +
      'such route, and a page-shaped answer replaces the whole App with the entry identity warning'
    );
  }
  if (!/^[0-9a-f]{32}$/.test(entryIdentityUrl.searchParams.get('nonce') ?? '')) {
    throw new Error(`/entry/identity was asked without a 32-hex nonce: ${entryIdentityAnswer.url()}`);
  }
  step('the entry identity read is a real 404, and the sign-in survived it');
  await page.getByRole('heading', { name: 'Sign in to the console' }).waitFor({ timeout: waitBudget(10_000) });
  step('login form rendered from an unauthenticated /session');
  await renderedAcceptance('signin-1280', 'signin', 'overview');
  await page.screenshot({ path: path.join(OUT, '01-login.png') });
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
    await renderedAcceptance(`signin-${width}`, 'signin', 'overview');
  }
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.emulateMedia({ forcedColors: 'active' });
  await renderedAcceptance('signin-forced-colors', 'signin', 'overview', { forcedColors: true });
  await page.emulateMedia({ forcedColors: 'none' });
  await page.evaluate(() => { document.documentElement.style.zoom = '2'; });
  await renderedAcceptance('signin-css-zoom-200-layout-simulation', 'signin', 'overview', { cssZoom: 2 });
  await page.evaluate(() => { document.documentElement.style.zoom = '1'; });
  await page.setViewportSize({ width: 1280, height: 900 });

  // **A REFUSED SIGN-IN IS AN ANNOUNCED SENTENCE.** The stub refuses `wrong-token`; the panel draws
  // the console's sentence as a role=alert, with the machine code in the title, and starts it with
  // a capital (audit-39 F6). The sentence names the next step (copy-clarity), so it is asserted in
  // full rather than by prefix: a bare "could not sign you in" leaves the operator without an act.
  // The real token is typed right after.
  await page.getByLabel('Operator token').fill('wrong-token');
  state.refuseSignIn = true;
  state.refusedSignInLogged = false;
  await page.getByRole('button', { name: 'Sign in' }).click();
  const signInAlert = page.getByRole('alert');
  await signInAlert.waitFor({ timeout: waitBudget(10_000) });
  const signInText = (await signInAlert.textContent())?.trim();
  if (signInText !== 'The console could not sign you in. Check the token and try again.') {
    throw new Error(`the refused sign-in read ${JSON.stringify(signInText)}`);
  }
  const signInCause = await signInAlert.getAttribute('title');
  if (signInCause !== '401 invalid_token') {
    throw new Error(`the refusal's cause was ${JSON.stringify(signInCause)}`);
  }
  // The browser's own resource-error line for the 401 arrives with the response, a beat later.
  // R4: wait for that line (the console listener above sets the flag) instead of sleeping 300 ms.
  // A line that never comes still continues, exactly as the sleep did.
  await waitForCondition(() => state.refusedSignInLogged, { timeout: 5_000 });
  state.refuseSignIn = false;
  step('a refused sign-in is an alert, its sentence capitalized, its cause in the title');
  // r48 AX1/AX2 (flag-gated): alert node by role+name; Tab focus order via focused prop.
  if (ax) {
    const { all, pruned } = await ax.snapshot('ax:sign-in-alert', 'signin-alert.ax.jsonl');
    const alerts = axFind(pruned, { role: 'alert' });
    // Dump-proven divergence (eval §4): Chromium computes the alert's AX name from `title`
    // ('401 invalid_token'); the sentence is a descendant StaticText. Assert both facts.
    if (alerts.length !== 1) throw new Error(`ax:sign-in-alert expected exactly 1 alert, got ${alerts.length}`);
    if (alerts[0].name !== '401 invalid_token') throw new Error(`ax:sign-in-alert expected AX name from title '401 invalid_token', got ${JSON.stringify(alerts[0].name)}`);
    const sentence = axDescendants(all, alerts[0]).some((n) => n.role === 'StaticText' && n.name === 'The console could not sign you in. Check the token and try again.');
    if (!sentence) throw new Error('ax:sign-in-alert alert has no descendant text \'The console could not sign you in. Check the token and try again.\'');
    step('ax:sign-in-alert');
    // Heading is not natively focusable; make it programmatically focusable (test-side only),
    // then wait for DOM focus to settle before each AX snapshot (focused prop lags the keypress).
    await page.evaluate(() => { const h = document.querySelector('h1'); if (h) { h.tabIndex = -1; h.focus(); } });
    await page.waitForFunction(() => document.activeElement?.tagName === 'H1', undefined, { timeout: waitBudget(5_000) });
    const seq = [];
    for (let tab = 0; tab < 5; tab++) {
      const prev = await page.evaluate(() => document.activeElement ? `${document.activeElement.tagName}:${document.activeElement.getAttribute('aria-label') ?? document.activeElement.textContent.slice(0, 40)}` : '');
      await page.keyboard.press('Tab');
      await page.waitForFunction((p) => {
        const el = document.activeElement;
        return el && `${el.tagName}:${el.getAttribute('aria-label') ?? el.textContent.slice(0, 40)}` !== p;
      }, prev, { timeout: waitBudget(5_000) });
      const snap = await ax.snapshot('ax:signin-focus-order', 'signin-focus-order.ax.jsonl');
      const focused = axFocused(snap.pruned);
      if (!focused) throw new Error(`ax:signin-focus-order Tab ${tab + 1} focused no AX node`);
      seq.push({ role: focused.role, name: focused.name });
      if (focused.role === 'button' && focused.name === 'Sign in') break;
    }
    const tokIdx = seq.findIndex((s) => s.role === 'textbox' && s.name === 'Operator token');
    const btnIdx = seq.findIndex((s) => s.role === 'button' && s.name === 'Sign in');
    const allowed = (s) => (s.role === 'textbox' && s.name === 'Operator token')
      || (s.role === 'button' && s.name === 'Sign in')
      || (s.role === 'heading' && s.name === 'Sign in to the console');
    if (tokIdx < 0 || btnIdx < 0 || tokIdx >= btnIdx) throw new Error(`ax:signin-focus-order expected textbox 'Operator token' before button 'Sign in', got ${JSON.stringify(seq)}`);
    if (seq.some((s) => !s.name)) throw new Error(`ax:signin-focus-order unnamed focus stop in ${JSON.stringify(seq)}`);
    if (seq.some((s) => !allowed(s))) throw new Error(`ax:signin-focus-order focus outside the sign-in form in ${JSON.stringify(seq)}`);
    step('ax:signin-focus-order');
  }
  await renderedAcceptance('signin-refused-1280', 'signin', 'overview');
  await page.screenshot({ path: path.join(OUT, '01b-login-refused.png') });

  await page.getByLabel('Operator token').fill(TOKEN);
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  step('signed in through /auth; the fleet is Home\'s zero state');
  // **THE DOOR IS WHERE THE PERSON ARRIVES - AND THE INSTALLER LIVES ON ACCESS NOW.** The block
  // used to be a permanent card on Home's first screen; it is a disclosure on Access, the
  // destination that owns bringing a machine in (the home-first-screen lane). It must still name
  // the file the console holds - its filename, size and short sha, all from `/installer` - and its
  // link must be the same-origin download, not a fetch the page turns into a blob.
  await clickWorkspace('Access');
  await page.getByRole('heading', { name: 'Access', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  const accessSetup = page.locator('details.access-setup');
  await accessSetup.waitFor({ timeout: waitBudget(10_000) });
  if ((await accessSetup.getAttribute('open')) !== null) {
    throw new Error('Access draws the installer open instead of behind a disclosure');
  }
  await accessSetup.locator('summary').click();
  const installerLink = accessSetup.getByRole('link', { name: 'Download Windows installer' });
  if ((await installerLink.getAttribute('href')) !== '/installer/download') {
    throw new Error(`the installer link points at ${await installerLink.getAttribute('href')}`);
  }
  if ((await installerLink.getAttribute('download')) === null) {
    throw new Error('the installer link is not a download');
  }
  const installerLine = (await accessSetup.locator('.installer .hint').textContent())?.trim();
  const expectedInstallerLine =
    'SummriseSetup-0.3.280.exe · 6.3 MiB · sha256 26d39c12…';
  if (installerLine !== expectedInstallerLine) {
    throw new Error(
      `the installer line read ${JSON.stringify(installerLine)}, expected ${JSON.stringify(expectedInstallerLine)}`
    );
  }
  // **THE SHORT HASH IS A PREFIX, AND THE FULL DIGEST IS ONE GESTURE AWAY.** The strip showed only
  // `sha256 26d39c12…` with no title and no copy; the 64 hex characters are the title now and a
  // labelled control copies them.
  const installerDigest = await accessSetup.locator('.installer .hint span[title]').first().getAttribute('title');
  if (installerDigest !== INSTALLER.sha256) {
    throw new Error(`the installer digest title read ${JSON.stringify(installerDigest)}`);
  }
  if ((await accessSetup.getByRole('button', { name: 'Copy digest' }).count()) !== 1) {
    throw new Error('the installer strip has no Copy digest control');
  }
  // THE INSTALLER IS AN ACCOUNT FACT, NOT A LIVE NUMBER: one read per visit, never a poll. The
  // counter can also catch Home's own mount read just before this navigation, so the assertion is
  // "the count stops moving", not an exact delta.
  // Both waits are observation windows (the claim is that nothing more happens), so they scale with
  // the host: a loaded machine gets a longer settle and a longer quiet window, not a shorter one.
  await page.waitForTimeout(waitBudget(800));
  const installerReads = state.installerRequests;
  await page.waitForTimeout(waitBudget(1200));
  if (state.installerRequests !== installerReads) {
    throw new Error(`the installer read polled: ${installerReads} -> ${state.installerRequests}`);
  }
  // **A SPARE FILE IS NOT THE PAGE'S CALL TO ACTION (the thirty-sixth list).** Measured on the live
  // page: an accent-filled `Download Windows installer` sat directly above the strip's own sentence
  // saying the fleet had already outrun that file. When the fleet is past the file the strip says
  // what it is for, and its download is a NEUTRAL control.
  const installerState = await page.evaluate(() => {
    const strip = document.querySelector('.access-setup .installer');
    const link = strip?.querySelector('a');
    return {
      heading: strip?.querySelector('h2')?.textContent?.trim() ?? '',
      linkClass: link?.className ?? '',
      stale: /already past this file/.test(strip?.textContent ?? '')
    };
  });
  if (installerState.stale) {
    if (!installerState.linkClass.includes('installer-spare')) {
      throw new Error(
        `the stale installer's download is still the loud control: ${JSON.stringify(installerState)}`
      );
    }
    if (installerState.heading !== 'Installer for a new or returning machine') {
      throw new Error(
        `the stale installer's heading still invites an install: ${installerState.heading}`
      );
    }
  }
  // **A FAILED INSTALLER READ SAYS SO (the fortieth list).** Measured live: with `/installer`
  // answering 500 the page lost the strip entirely - 100 px gone, no sentence, no retry - because
  // the hook's `catch` set the same `null` that "not read yet" used. This leg breaks the read in
  // the page's own origin and refuses a page that answers with silence.
  await page.route('**/installer', (route) =>
    route.fulfill({ status: 500, body: JSON.stringify({ error: 'the gate broke it on purpose' }) })
  );
  await page.reload({ waitUntil: 'domcontentloaded' });
  // **WAIT FOR THE PAGE, NOT FOR A STOPWATCH.** A fixed sleep is a guess about a loaded machine:
  // when it expires the strip may not be drawn yet, and the leg then reports "silence". Wait for
  // the element the assertion is about; a strip that never comes still fails below with its own
  // sentence, so the catch does not hide the bug this leg exists to catch.
  // The strip sits inside the closed `<details class="card access-setup">`: `page.reload()` rebuilds
  // the document with its disclosure shut, so a failed read's strip is in the DOM but never
  // visible. Wait for it to be attached (drawn), not for Playwright's default `visible`, which
  // would burn the whole 30 s budget on the closed disclosure and be swallowed by the catch.
  await page
    .locator('.access-setup .installer')
    .waitFor({ state: 'attached', timeout: waitBudget(30_000) })
    .catch(() => {});
  const failedInstaller = await page.evaluate(() => {
    const strip = document.querySelector('.access-setup .installer');
    if (!strip) return { present: false, text: '', retry: false, download: false };
    return {
      present: true,
      text: (strip.textContent ?? '').replace(/\s+/g, ' ').trim(),
      retry: [...strip.querySelectorAll('button')].some((b) =>
        /Try the installer again/i.test(b.textContent ?? '')
      ),
      download: [...strip.querySelectorAll('a')].some((a) =>
        /Download Windows installer/.test(a.textContent ?? '')
      )
    };
  });
  if (!failedInstaller.present) {
    throw new Error('a failed installer read drew nothing at all - the page answered with silence');
  }
  if (!/could not be read/.test(failedInstaller.text)) {
    throw new Error(`a failed installer read did not say so: "${failedInstaller.text}"`);
  }
  if (failedInstaller.download) {
    throw new Error('a failed installer read still offers the download it does not have');
  }
  if (!failedInstaller.retry) {
    throw new Error('a failed installer read offers no retry');
  }
  await page.unroute('**/installer');
  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **A ZERO FLEET'S NEXT STEP IS ONE CARD (the fortieth list).** Measured live at 1440 on a fleet
  // of zero: `page-head` 65, `empty-state` 100, and the installer strip 66 BELOW both — with the
  // empty state's sentence saying "start with the installer below". The page's next step was its
  // smallest block, drawn last, described by the block above it. Now there is ONE card: what to do,
  // the door, and the file's facts — and one installer door on the whole page, not two.
  // **THE PLANTED 500 BELONGS TO THE LEG ABOVE.** `page.route` registrations stack and the most
  // recent wins, so the zero-fleet leg asked `/installer`, got this leg's 500, and drew the FAILED
  // card — measured as `heading: "Add your first machine", hasDoor: false`. Detach it first; the
  // measurement above is already taken.
  // **A READ IN FLIGHT RESERVES THE SHAPE IT WILL DRAW — MEASURED ON THE RENDERED PAGE (the hundred-and-fifteenth
  // list).** Every gate that asked about this atom read the SHEET: `.skeleton-row`'s radius is a token, the bar's
  // corner is the contract's. **The sheet is not what a reader sees** — a `gap` can be right in the rule and
  // overridden by a later block, and a `role` can sit on an element whose rows are missing.
  // The read is held on the ANSWER (`delayMs`), the page is reloaded, and the live region is read off the DOM.
  const HELD_MS = 2_500;
  state.fleetDelayMs = HELD_MS;
  await page.unroute('**/installer');
  await page.reload({ waitUntil: 'domcontentloaded' });
  // The skeleton exists for exactly as long as the read is out, so it is waited FOR, not waited out.
  // **AND `domcontentloaded` IS BEFORE THE FIRST RENDER**: the first draft read the DOM the instant the reload
  // resolved and concluded "no skeleton drawn" — a probe measuring its own timing.
  await page.locator('.skeleton-list').first().waitFor({ state: 'visible', timeout: waitBudget(5_000) });
  const skeleton = await page.evaluate(() => {
    const list = document.querySelector('.skeleton-list');
    if (!list) return null;
    // The Skeleton atom names its live region through `aria-labelledby` + visually hidden text
    // (`ui/Skeleton.tsx`: the hidden label is the region's NAME); the older hand-rolled skeletons
    // on this page carried `aria-label` directly. Read the accessible name either way, so the
    // "names no read" assertion below reads the name the page actually exposes rather than
    // passing only on one attribute spelling of it.
    const accessibleName = (node) => {
      const ariaLabel = node.getAttribute('aria-label');
      if (ariaLabel && ariaLabel.trim()) return ariaLabel.trim();
      const ids = (node.getAttribute('aria-labelledby') ?? '').split(/\s+/).filter(Boolean);
      const labelledBy = ids.map((id) => document.getElementById(id)?.textContent ?? '').join(' ').trim();
      return labelledBy || null;
    };
    const rows = [...list.children].filter((c) => /skeleton-row/.test(c.className));
    const firstRow = rows[0] ?? null;
    const bar = firstRow?.querySelector('.skeleton') ?? null;
    const rowStyle = firstRow ? getComputedStyle(firstRow) : null;
    return {
      role: list.getAttribute('role'),
      label: accessibleName(list),
      w: Math.round(list.getBoundingClientRect().width),
      h: Math.round(list.getBoundingClientRect().height),
      rows: rows.length,
      gap: parseFloat(getComputedStyle(list).rowGap) || 0,
      rowRadius: rowStyle ? parseFloat(rowStyle.borderTopLeftRadius) : 0,
      rowPad: rowStyle ? parseFloat(rowStyle.paddingTop) : 0,
      barRadius: bar ? parseFloat(getComputedStyle(bar).borderTopLeftRadius) : 0
    };
  });
  if (skeleton === null) {
    throw new Error(`a read held ${HELD_MS} ms drew no skeleton — the loading state is not rendered`);
  }
  // The atoms follow the S5 tokens the skeleton renders through: the row is `--radius-sm`
  // (`--s5-r-nav` = 12px) and the shimmer bar is `--radius-xs` (`--s5-r-control` = 10px). The old
  // 10/6 pair was the A3 palette's; the S5 promotion (773d07af) changed the rendered values.
  const LOADING = { rows: 3, rowRadius: 12, rowPad: 12, gap: 8, barRadius: 10 };
  for (const [key, want] of Object.entries(LOADING)) {
    if (skeleton[key] !== want) {
      throw new Error(`the rendered skeleton's ${key} is ${skeleton[key]}, the atom says ${want}`);
    }
  }
  if (skeleton.role !== 'status') {
    throw new Error(`the rendered skeleton's role is ${JSON.stringify(skeleton.role)}, not a live region`);
  }
  if (!skeleton.label) {
    throw new Error('the rendered skeleton names no read; a shimmer is not a statement');
  }
  step(
    `a fleet read held ${HELD_MS} ms drew a RENDERED skeleton ${skeleton.w}x${skeleton.h}: ` +
      `role="${skeleton.role}" name=${JSON.stringify(skeleton.label)}, ${skeleton.rows} rows, ` +
      `radius ${skeleton.rowRadius}, pad ${skeleton.rowPad}, gap ${skeleton.gap}, bar ${skeleton.barRadius}`
  );
  // Release the hold and let the real fleet arrive; the zero-fleet leg below starts from a clean state.
  state.fleetDelayMs = 0;
  await page.unroute('**/installer');
  state.emptyFleet = true;
  await page.reload({ waitUntil: 'domcontentloaded' });
  // The installer is its own request, so the card lands before its door does. Wait for the DOOR,
  // not for a fixed interval — a page still assembling is not a page that failed.
  await page
    .locator('[data-testid="first-run"] a[href="/installer/download"]')
    .waitFor({ timeout: waitBudget(10_000) })
    .catch(() => {});
  // R4: the door is drawn; wait for its entrance/layout transitions to settle instead of sleeping
  // 600 ms before reading the card's geometry.
  await waitForAnimationsSettled();
  const firstRun = await page.evaluate(() => {
    const card = document.querySelector('[data-testid="first-run"]');
    const strip = document.querySelector('.installer.installer-strip');
    const pageEl = document.querySelector('.page');
    const doors = [...document.querySelectorAll('a[href="/installer/download"]')].filter((a) => {
      const r = a.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    }).length;
    return {
      card: card
        ? {
            h: Math.round(card.getBoundingClientRect().height),
            y: Math.round(card.getBoundingClientRect().y),
            heading: (card.querySelector('h2')?.textContent ?? '').trim(),
            hasDoor: [...card.querySelectorAll('a[href="/installer/download"]')].length > 0,
            text: (card.textContent ?? '').replace(/\s+/g, ' ').trim().slice(0, 120)
          }
        : null,
      strip: strip ? Math.round(strip.getBoundingClientRect().height) : null,
      doors,
      blocks: pageEl ? [...pageEl.children].map((k) => (k.className ?? '').toString().slice(0, 26)) : []
    };
  });
  if (firstRun.card === null) {
    throw new Error('a fleet of zero drew no first-run card');
  }
  if (!firstRun.card.hasDoor) {
    throw new Error(
      'the first-run card does not carry the installer door: ' + JSON.stringify(firstRun)
    );
  }
  if (/Add your first machine/.test(firstRun.card.heading)) {
    throw new Error(
      `the first-run card still says "${firstRun.card.heading}" while it draws the installer door`
    );
  }
  if (firstRun.strip !== null) {
    throw new Error(
      'the installer strip is drawn beside the first-run card — the page says its next step twice'
    );
  }
  if (firstRun.doors !== 1) {
    throw new Error(`a fleet of zero draws ${firstRun.doors} installer doors`);
  }
  step(
    `a fleet of zero is one card, ${firstRun.card.h} px, headed "${firstRun.card.heading}", ` +
      `with ${firstRun.doors} installer door and no second strip`
  );
  state.emptyFleet = false;
  await page.reload({ waitUntil: 'domcontentloaded' });
  // R4: the reloaded Overview draws a work card per machine once /fleet answers. Wait for that
  // card (the fleet the picker below reads), not for a stopwatch; a fleet that never loads still
  // fails the picker's row assertion below with its own sentence.
  await page
    .locator('.machine-work-grid .machine-work-card')
    .first()
    .waitFor({ state: 'visible', timeout: waitBudget(10_000) })
    .catch(() => {});
  await waitForAnimationsSettled();

  step(
    `a failed installer read says so and offers the retry: "${failedInstaller.text.slice(0, 80)}"`
  );

  step(
    `the installer's state is honest: "${installerState.heading}", its download is a ` +
      `${installerState.linkClass.includes('installer-spare') ? 'spare' : 'neutral'} control on Access`
  );

  step(
    `the fleet's zero state offers ${INSTALLER.filename} (${installerLine}) from /installer/download`
  );
  await page.screenshot({ path: path.join(OUT, '02-machines.png') });

  // **NO MACHINE SELECTED: THE PICKER IS THE PAGE (audit-40 F7).** The rail's Device entry used
  // to open a page headed `Terminal` with the full tab strip above `Choose a machine`, inviting five
  // surfaces that cannot run until a machine is chosen. The title is the question now; the tabs and
  // Connect wait for the answer.
  await clickWorkspace('Device');
  await page
    .getByRole('heading', { name: 'Choose a machine', exact: true, level: 1 })
    .waitFor({ timeout: waitBudget(10_000) });
  const pickerFacts = await page.evaluate(() => ({
    h1: document.querySelector('.device-page h1')?.textContent?.trim() ?? '',
    tabs: document.querySelectorAll('.device-tabs').length,
    visibleConnect: [...document.querySelectorAll('button')].filter(
      (button) =>
        button.getAttribute('aria-label') === 'Connect a client' &&
        button.getBoundingClientRect().width > 0
    ).length,
    rows: document.querySelectorAll('.picker li').length,
    opens: [...document.querySelectorAll('.picker li > button')].map((button) => ({
      label: button.getAttribute('aria-label') ?? '',
      text: button.textContent?.trim() ?? ''
    })),
    states: [...document.querySelectorAll('.picker-state')].map((state) => ({
      text: state.textContent?.trim() ?? '',
      title: state.getAttribute('title') ?? '',
      visible: state.getClientRects().length > 0
    })),
    versions: [...document.querySelectorAll('.picker-details .chip')].map((chip) =>
      chip.textContent?.trim() ?? ''
    )
  }));
  if (pickerFacts.h1 !== 'Choose a machine') {
    throw new Error(`Device without a machine is headed ${JSON.stringify(pickerFacts.h1)}`);
  }
  if (pickerFacts.tabs !== 0) {
    throw new Error(`Device without a machine drew ${pickerFacts.tabs} tab strip(s)`);
  }
  if (pickerFacts.visibleConnect !== 0) {
    throw new Error(
      `Device without a machine drew ${pickerFacts.visibleConnect} Connect button(s)`
    );
  }
  if (pickerFacts.rows !== 4 || pickerFacts.opens.length !== 4) {
    throw new Error(
      `the picker drew ${pickerFacts.rows} rows and ${pickerFacts.opens.length} Open buttons, not 4`
    );
  }
  // **ONE VERB (audit-44 F9).** `Use` becomes `Open`, the same verb as Home's attention row, its
  // summary and the fleet row's accessible name.
  for (const door of pickerFacts.opens) {
    if (!door.label.startsWith('Open ') || door.text !== 'Open') {
      throw new Error(`the picker's door reads ${JSON.stringify(door)}, expected Open <machine>`);
    }
  }
  // **THE STATE IS A WORD, NOT A COLOUR, AND THE VERSION KEEPS ITS V.** The words were `.sr-only`
  // under an `aria-hidden` dot, and the chip dropped the `v` Home's column carries.
  if (pickerFacts.states.length !== 4) {
    throw new Error(`the picker drew ${pickerFacts.states.length} state words, not 4`);
  }
  for (const state of pickerFacts.states) {
    if (!state.visible || (state.text !== 'online' && state.text !== 'offline')) {
      throw new Error(`the picker's state word reads ${JSON.stringify(state)}`);
    }
    if (state.text === 'online' && !/^online · seen .+ ago$/.test(state.title)) {
      throw new Error(`the online state's title reads ${JSON.stringify(state.title)}`);
    }
  }
  if (pickerFacts.versions.length !== 4 || pickerFacts.versions.some((v) => !/^v\d/.test(v))) {
    throw new Error(`the picker's versions read ${JSON.stringify(pickerFacts.versions)}`);
  }
  step(
    `Device with no machine is headed "${pickerFacts.h1}", with no tab strip and no Connect; ` +
      `the picker lists ${pickerFacts.rows} machines`
  );
  await page.screenshot({ path: path.join(OUT, '02b-device-picker.png') });
  // The service chip is a button, not secondary decoration: its hit height is pinned here because
  // a `min-height: 0` used to suppress the chip floor and leave a ~19px target (under WCAG 2.5.8).
  // It is measured at 390, where the touch medium is in force, then the desktop view is restored.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(300));
  await assertTouchTargets('.picker', 'Phone machine picker', { strict: ['.picker-service'] });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(300));
  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **#signin WHILE SIGNED IN LEADS WITH BACK (audit-40 F8).** The panel was headed `Sign in to the
  // console` while its sentence said the tab already was, and the credential form was the primary.
  // The title names the state, Back is the primary action, and the token form is behind one
  // disclosure.
  await page.evaluate(() => {
    window.location.hash = '#signin';
  });
  await page
    .getByRole('heading', { name: 'You are signed in', exact: true })
    .waitFor({ timeout: waitBudget(10_000) });
  const signInPanel = await page.evaluate(() => {
    const heading = document.querySelector('.login h1')?.textContent?.trim() ?? '';
    const back = [...document.querySelectorAll('.login button')].find(
      (button) => button.textContent?.trim() === 'Back to the console'
    );
    const disclosure = document.querySelector('.login details');
    const token = document.querySelector('.login #token');
    return {
      heading,
      backPrimary: back?.classList.contains('primary') ?? false,
      disclosureOpen: disclosure?.hasAttribute('open') ?? true,
      hasDisclosure: disclosure !== null,
      tokenInsideDisclosure: token !== null && disclosure?.contains(token) === true,
      signInTitle: document.title
    };
  });
  if (signInPanel.heading !== 'You are signed in') {
    throw new Error(`#signin while signed in is headed ${JSON.stringify(signInPanel.heading)}`);
  }
  if (!signInPanel.backPrimary) {
    throw new Error('#signin while signed in does not lead with a primary Back to the console');
  }
  if (
    !signInPanel.hasDisclosure ||
    signInPanel.disclosureOpen ||
    !signInPanel.tokenInsideDisclosure
  ) {
    throw new Error(
      '#signin while signed in does not keep the token form behind a closed disclosure'
    );
  }
  if (signInPanel.signInTitle !== 'Signed in · Summrise console') {
    throw new Error(`#signin's tab title read ${JSON.stringify(signInPanel.signInTitle)}`);
  }
  step(
    '#signin while signed in is headed "You are signed in", titled "Signed in", leads with a ' +
      'primary Back and keeps the token form behind a closed disclosure'
  );
  await page.screenshot({ path: path.join(OUT, '02c-signin-signed-in.png') });
  await page.getByRole('button', { name: 'Back to the console' }).click();
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **AN OFFLINE MACHINE'S AGE IS THE NEWEST EVIDENCE.** No frame survived the console restart; the
  // registry's connect time is two hours old, the open close is 1 h 49 m old, and the pair in
  // `last_outage` is from an earlier absence. The row must read the open close at the desktop width,
  // and the attention sentence must state the same age.
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(200));
  await clickWorkspace('Machines');
  await page.getByRole('heading', { name: 'Machines', level: 1, exact: true }).waitFor({ timeout: waitBudget(10_000) });
  const offlineRow1440 = page.locator('tr.fleet-row', {
    has: page.getByRole('button', { name: /^Open DESKTOP-14RJCR8/ })
  });
  const offlineState1440 = (await offlineRow1440.locator('.fleet-state').textContent())?.trim();
  if (offlineState1440 !== 'offline · last seen 1h 49m ago') {
    throw new Error(`the offline row read "${offlineState1440}" at 1440`);
  }
  step(`at 1440 the offline row says "${offlineState1440}"`);

  // **HOME IS THE VERDICT AND THE NEXT ACTION.** The page's first fact is one large sentence from
  // the fleet read: three of four machines are online, and every machine needs a person (14R is
  // away, and all four run behind the staged 0.3.280 file). The block below names each problem in
  // one row with the door that opens that machine.
  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', level: 1, exact: true }).waitFor({ timeout: waitBudget(10_000) });
  // The fleet's verdict is ONE line where four equal metric cards used to be, computed once by
  // fleetFacts. Read the rendered line and its four spans, so the totals are proved from the page.
  const facts1440 = await page.evaluate(() => {
    const summary = document.querySelector('section[aria-label="Fleet summary"]');
    const spans = Object.fromEntries(
      [...(summary?.querySelectorAll('.home-verdict-line > span') ?? [])].map((span) => [
        span.className.replace('home-verdict-', ''),
        span.textContent?.trim() ?? ''
      ])
    );
    return {
      lines: summary?.querySelectorAll('.home-verdict-line').length ?? 0,
      text: summary?.querySelector('.home-verdict-line')?.textContent?.replace(/\s+/g, ' ').trim() ?? '',
      spans
    };
  });
  for (const [key, value] of Object.entries({ online: '3 online', offline: '1 offline', attention: '4 needing attention', total: '4 machines' })) {
    if (facts1440.spans[key] !== value) {
      throw new Error(`Home's ${key} verdict read ${JSON.stringify(facts1440.spans[key])} at 1440, expected ${JSON.stringify(value)}`);
    }
  }
  if (facts1440.lines !== 1) throw new Error(`Home draws ${facts1440.lines} verdict lines, not one`);
  step(`at 1440 Home's fleet verdict is one line: "${facts1440.text}"`);
  const attention1440 = await page.evaluate(() => {
    const block = document.querySelector('.attention');
    if (!block) return null;
    return {
      // **THE LABEL IS THE BLOCK'S NAME, WHATEVER ITS TAG (the hundred-and-fifth list).** This read `h2` — and
      // the block drew an `h2` at the EYEBROW's size (10/600, uppercase) where the atom says `h2` is 17/600,
      // so the tag and the size disagreed and the tag is what a screen reader hears. The label is `.attention-label`
      // now; the sentence a person reads has not changed, which is what this step is for.
      heading: block.querySelector('.attention-label, h2')?.textContent?.trim() ?? '',
      top: Math.round(block.getBoundingClientRect().top),
      rows: [...block.querySelectorAll('.attention-row')].map((row) => ({
        name: row.querySelector('.attention-machine')?.textContent?.trim() ?? '',
        problems: [...row.querySelectorAll('.attention-problems li')].map((problem) =>
          problem.textContent?.trim() ?? ''
        ),
        door: row.querySelector('button')?.getAttribute('aria-label') ?? '',
        doorText: row.querySelector('button')?.textContent?.trim() ?? '',
        doors: row.querySelectorAll('button').length
      }))
    };
  });
  if (attention1440 === null) {
    throw new Error('Home drew no Needs attention block with four machines that need one');
  }
  if (attention1440.heading !== 'Needs attention') {
    throw new Error(`the attention block's heading read ${JSON.stringify(attention1440.heading)}`);
  }
  // **ONE ROW PER MACHINE, ITS PROBLEMS UNDER IT, ONE DOOR (audit-40 F6).** The verdict counts
  // machines, so four machines with five problems are four rows; the two-door 14R and the four
  // identical buttons were the measured defect.
  // **EACH ROW NAMES THE DISTANCE, NOT ONLY THE VERDICT (the twenty-eighth list, item 4).** The
  // fixture's machines all run 0.3.42 against the staged 0.3.280, so every behind clause reads the
  // same numbers — which is exactly what the operator's page could not say at all: it printed
  // `Behind the release.` and left the machine's own build 445 px below, in the table.
  const expectedMachines = [
    {
      name: 'DESKTOP-9VH92BJ',
      problems: ['On v0.3.42 · behind 0.3.280.']
    },
    {
      name: 'DESKTOP-14RJCR8',
      problems: ['offline · last seen 1h 49m ago', 'On v0.3.42 · behind 0.3.280.']
    },
    {
      name: 'DESKTOP-CPH4KB2',
      problems: ['On v0.3.42 · behind 0.3.280.']
    },
    {
      name: 'DESKTOP-7QK3MN2',
      problems: ['On v0.3.42 · behind 0.3.280.']
    }
  ];
  const seenMachines = attention1440.rows.map((row) => ({
    name: row.name,
    problems: row.problems
  }));
  if (JSON.stringify(seenMachines) !== JSON.stringify(expectedMachines)) {
    throw new Error(`the attention rows read ${JSON.stringify(seenMachines)}`);
  }
  for (const row of attention1440.rows) {
    if (row.door !== `Open machine for ${row.name}`) {
      throw new Error(
        `the ${row.name} row's door reads ${JSON.stringify(row.door)}, expected one for that machine`
      );
    }
    if (row.doorText !== 'Open') {
      throw new Error(
        `the ${row.name} row's visible door reads ${JSON.stringify(row.doorText)}, not Open`
      );
    }
    if (row.doors !== 1) {
      throw new Error(`the ${row.name} row drew ${row.doors} doors, not one`);
    }
  }
  // The release is the installer's version; the console's own build is another scheme (audit-40
  // F10), so no row may call the staged 0.3.280 "the console".
  const attentionText1440 = attention1440.rows
    .flatMap((row) => [row.name, ...row.problems])
    .join(' ');
  if (/the console has/i.test(attentionText1440)) {
    throw new Error(`an attention row calls the release the console: "${attentionText1440}"`);
  }
  // **ONE RELEASE POSITION, ONE VERSION POSITION (audit-43 F2), AND EVERY ROW SAYS ITS DISTANCE
  // (the twenty-eighth list, item 4).** The block names the target release once; a row names that
  // machine's own build, so "behind" is a number the reader can see rather than a pointer to the
  // table 445 px below.
  const releaseLine = (await page.locator('.attention-release').textContent())?.trim();
  if (releaseLine !== 'The release is 0.3.280; the machines below are not on it.') {
    throw new Error(`the attention block's release line read ${JSON.stringify(releaseLine)}`);
  }
  if ((await page.locator('.attention-release').count()) !== 1) {
    throw new Error('the attention block states the release more than once');
  }
  // The old rule forbade a version in the block at all; that rule was the defect (item 4) — the row
  // must say how far behind. What still must not happen is the CONSOLE's own build being called a
  // release, or a row naming a machine's build twice.
  const rowVersions = attention1440.rows.map((row) => (row.problems.join(' ').match(/v?\d+\.\d+\.\d+/g) ?? []).length);
  if (rowVersions.some((count) => count > 2)) {
    throw new Error(`an attention row repeats a version: "${attentionText1440}"`);
  }
  // **THE RELEASE LINE NAMES THE NUMBER IT MEASURES (the thirty-third list).** Measured on
  // `0.3.273-ux129`: the fleet ran 0.3.292/0.3.275/0.3.292/0.3.291 while the installer was 0.3.291,
  // and Home said `The release is 0.3.291; the machines below are not on it.` — three of four were
  // on or past it. The block measures against the newer of the fleet's newest build and the staged
  // installer, and its sentence says which of the two it is; this leg checks both halves.
  const releaseTarget = await page.evaluate(async () => {
    const parse = (text) => {
      const match = /(\d+\.\d+\.\d+)/.exec(text ?? '');
      return match ? match[1].split('.').map(Number) : null;
    };
    const compare = (a, b) => {
      for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
        const diff = (a[i] ?? 0) - (b[i] ?? 0);
        if (diff !== 0) return diff;
      }
      return 0;
    };
    const line = document.querySelector('.attention-release')?.textContent?.trim() ?? '';
    // The installer strip is on Access now, so the target's second number is read from the same
    // answer the page reads (`/installer`), not from a DOM echo that no longer exists here.
    const answer = await fetch('/installer')
      .then((response) => (response.ok ? response.json() : null))
      .catch(() => null);
    const installer = answer?.available ? parse(answer.version) : null;
    const builds = [...document.querySelectorAll('.machine-work-facts dd')].map(
      (node) => parse(node.textContent)
    );
    const newest = builds.filter(Boolean).sort(compare).pop() ?? null;
    return {
      line,
      installer,
      newest,
      fleetForm: /in the fleet is/.test(line),
      releaseForm: /The release is/.test(line)
    };
  });
  if (releaseTarget.line === '') {
    throw new Error('the attention block draws no release line');
  }
  if (releaseTarget.newest === null || releaseTarget.installer === null) {
    throw new Error(`the release line has no number to check: ${JSON.stringify(releaseTarget)}`);
  }
  // The newer of the two is the target, and the sentence must be the form that names it. A tie
  // takes the fleet's form: the machines' own builds are the page's subject.
  const compare = (a, b) => {
    for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
      const diff = (a[i] ?? 0) - (b[i] ?? 0);
      if (diff !== 0) return diff;
    }
    return 0;
  };
  const installerLeads = compare(releaseTarget.newest, releaseTarget.installer) < 0;
  const named = /(?:The release is|in the fleet is) (\d+\.\d+\.\d+)/.exec(releaseTarget.line)?.[1];
  if (installerLeads ? !releaseTarget.releaseForm : !releaseTarget.fleetForm) {
    throw new Error(
      `the release line names the wrong subject (fleet ${releaseTarget.newest} vs installer ` +
        `${releaseTarget.installer}): "${releaseTarget.line}"`
    );
  }
  const expected = installerLeads ? releaseTarget.installer : releaseTarget.newest;
  if (named !== expected.join('.')) {
    throw new Error(
      `the release line says ${named}, but the target it should name is ${expected.join('.')}: ` +
        `"${releaseTarget.line}"`
    );
  }
  step(
    `the release line names its own target: "${releaseTarget.line}" (fleet newest ` +
      `${releaseTarget.newest.join('.')}, installer ${releaseTarget.installer.join('.')})`
  );

  step(
    `the fleet verdict reads "${facts1440.text}"; Needs attention lists ${attention1440.rows.length} machines ` +
      `with ${attention1440.rows.reduce((sum, row) => sum + row.problems.length, 0)} problems, ` +
      `one release line ("${releaseLine}") and one door each`
  );

  // **THE FLEET IS A TABLE, NOT A SECOND ACTIVITY.** Machine / Status / Version / Started are the
  // four facts; the names are the scale's 17 px semibold, the dot sits with its word and the version
  // is a chip.
  // No row draws `client calls`: that counter is Activity's noun and it made Home read like a copy.
  await clickWorkspace('Machines');
  await page.locator('.fleet-inventory .fleet-row').first().waitFor({ timeout: waitBudget(10_000) });
  const fleet1440 = await page.evaluate(() => {
    const table = document.querySelector('table.fleet-table');
    const first = table?.querySelector('.fleet-name');
    const rows = [...document.querySelectorAll('tr.fleet-row')].map((row) => ({
      name: row.querySelector('.fleet-name')?.textContent?.trim() ?? '',
      status: row.querySelector('.fleet-state')?.textContent?.trim() ?? '',
      version: row.querySelector('.fleet-build')?.textContent?.trim() ?? '',
      started: row.querySelector('.fleet-verdict')?.textContent?.trim() ?? null,
      work: row.querySelector('.fleet-work')?.textContent?.trim() ?? null,
      cells: row.querySelectorAll('td').length,
      height: Math.round(row.getBoundingClientRect().height),
      targets: [...row.querySelectorAll('button, summary')].filter((el) => el.checkVisibility({ checkVisibilityCSS: true })).map((el) => {
        const rect = el.getBoundingClientRect(), outer = row.getBoundingClientRect();
        return { text: (el.getAttribute('aria-label') || el.textContent).trim(), height: rect.height, width: rect.width,
          contained: rect.left >= outer.left - 1 && rect.right <= outer.right + 1 && rect.top >= outer.top - 1 && rect.bottom <= outer.bottom + 1 };
      }),
      nameSize: first ? Number.parseFloat(getComputedStyle(first).fontSize) : 0,
      nameWeight: first ? getComputedStyle(first).fontWeight : '',
      dot: (() => {
        const dot = row.querySelector('.fleet-status .dot');
        return dot ? getComputedStyle(dot).backgroundColor : null;
      })()
    }));
    const tableBox = table?.getBoundingClientRect();
    return {
      headers: [...(table?.querySelectorAll('thead th') ?? [])].map((th) =>
        th.textContent?.trim() ?? ''
      ),
      rows,
      text: document.querySelector('.page')?.textContent ?? '',
      tableTop: tableBox ? Math.round(tableBox.top) : null,
      tableBottom: tableBox ? Math.round(tableBox.bottom) : null,
      installer: document.querySelectorAll('.installer').length
    };
  });
  if (
    JSON.stringify(fleet1440.headers) !==
    JSON.stringify(['Machine', 'Status', 'Version', 'Started', 'Actions'])
  ) {
    throw new Error(`the fleet table's headers read ${JSON.stringify(fleet1440.headers)}`);
  }
  if (fleet1440.rows.length !== 4) {
    throw new Error(`the fleet drew ${fleet1440.rows.length} rows at 1440`);
  }
  // **14, NOT 17 (the hundred-and-forty-third list).** Measured on the live page 2026-11-12: the roster drew a
  // machine's name at 17/600 while the warning card above it drew the same fact at 14/600 — the reference block louder
  // than the answer. One object, one rung; this gate holds the roster's name to the rung the attention row uses.
  if (fleet1440.rows[0].nameSize !== 14 || fleet1440.rows[0].nameWeight !== '600') {
    throw new Error(
      `the fleet name read ${fleet1440.rows[0].nameSize}px/${fleet1440.rows[0].nameWeight}, ` +
        "not the object rung's 14px/600"
    );
  }
  for (const row of fleet1440.rows) {
    if (row.cells !== 5) throw new Error(`the ${row.name} row has ${row.cells} cells, not 5`);
    if (row.work !== null) throw new Error(`the ${row.name} row still draws a client-call counter`);
    if (row.version !== 'v0.3.42') {
      throw new Error(`the ${row.name} row's version read "${row.version}"`);
    }
    if (!row.status) throw new Error(`the ${row.name} row lost its status`);
    if (!row.dot) throw new Error(`the ${row.name} row lost its status dot`);
    if (!row.targets.length || row.targets.some((target) => target.height < 31.99 || target.width < 31.99 || !target.contained)) throw new Error(`the ${row.name} inventory row has clipped or undersized actions: ${JSON.stringify(row.targets)}`);
  }
  if (/\bclient calls?\b/.test(fleet1440.text)) {
    throw new Error('Home still draws a client-call counter');
  }
  const onlineRow1440 = fleet1440.rows.find((row) => row.name === 'DESKTOP-9VH92BJ');
  const startText1440 = onlineRow1440?.started ?? '';
  // **STARTED IS THE AGE; THE VERSION COLUMN OWNS THE VERSION.** The row used to read
  // `v0.3.42` and `started 0.3.42 · 1h ago` in adjacent cells; the start keeps its update answer
  // and states only when.
  if (startText1440 !== '1h ago (update to 0.3.43 refused)') {
    throw new Error(`the online row's start line read "${startText1440}"`);
  }
  if (startText1440.includes('0.3.42')) {
    throw new Error(`the row's Started cell repeats the Version cell: "${startText1440}"`);
  }
  const startTitle = await page
    .locator('tr.fleet-row', {
      has: page.getByRole('button', { name: /^Open DESKTOP-9VH92BJ/ })
    })
    .locator('.fleet-verdict')
    .getAttribute('title');
  const startInstant = new Date(NOW - 60 * 60_000).toISOString();
  if (!startTitle?.includes(`(${startInstant})`)) {
    throw new Error(`the row's start title "${startTitle}" does not carry the exact instant`);
  }
  if (fleet1440.installer !== 0) {
    throw new Error('Machines still draws the installer strip, which moved to Access');
  }
  if (await page.locator('.metric-grid, .machine-work-grid').count()) throw new Error('Machines repeats the Overview cards instead of a dedicated inventory');
  step(
    `the fleet is a 4-row table (${fleet1440.rows
      .map((row) => `${row.name} ${row.height}px`)
      .join(', ')}), 14 px names, a version chip and a start line; no installer`
  );

  // New inventory controls filter the actual fleet without changing its total or selection.
  const inventory = page.getByRole('region', { name: 'Machine inventory', exact: true });
  const statusFilters = inventory.getByRole('group', { name: 'Machine status', exact: true });
  for (const [label, count] of [['Online', 3], ['Offline', 1], ['Needs attention', 4], ['All', 4]]) {
    await statusFilters.getByRole('button', { name: label, exact: true }).click();
    await page.waitForFunction((count) => document.querySelectorAll('.fleet-inventory .fleet-row').length === count, count, { timeout: waitBudget(10_000) });
    if ((await inventory.locator('.fleet-results').textContent()).trim() !== `${count} of 4 machines`) throw new Error(`Inventory ${label} misstates its interval/total`);
  }
  await inventory.getByLabel('Search machines', { exact: true }).fill('cph4kb2');
  await page.waitForFunction(() => document.querySelectorAll('.fleet-inventory .fleet-row').length === 1, null, { timeout: waitBudget(10_000) });
  if (!(await inventory.locator('.fleet-name').textContent()).includes('CPH4KB2')) throw new Error('Inventory search lost its actual matched machine');
  await inventory.getByLabel('Search machines', { exact: true }).fill('no-such-machine');
  await inventory.getByRole('heading', { name: 'No machines match these filters.', exact: true }).waitFor({ timeout: waitBudget(10_000) });
  if (await inventory.locator('.fleet-row').count()) throw new Error('No-match inventory retained unrelated rows');
  await inventory.getByRole('button', { name: 'Clear filters', exact: true }).click();
  await page.waitForFunction(() => document.querySelectorAll('.fleet-inventory .fleet-row').length === 4, null, { timeout: waitBudget(10_000) });
  step('Machines search/status/no-match/clear preserve the real four-machine inventory');
  await clickWorkspace('Overview');
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(200));

  // **THE ATTENTION DOOR OPENS THE MACHINE (audit-43 F1).** The measured `Open machine` selected
  // the machine and left #home, so the one action the block exists for did nothing where the
  // operator was looking. It now selects and opens Device → Machine, where an absent machine's
  // last facts live.
  const entries = () => page.evaluate(() => history.length);
  const beforeAttention = await entries();
  await page.getByRole('button', { name: 'Open machine for DESKTOP-CPH4KB2' }).click();
  await page.getByRole('heading', { name: 'Machine operations', exact: true, level: 2 }).waitFor({ timeout: waitBudget(10_000) });
  const attentionHash = await page.evaluate(() => window.location.hash);
  // The machine rides the fragment as `?machine=`; the door's position is the part before it.
  if (attentionHash.split('?')[0] !== '#device/machine') {
    throw new Error(`the attention door landed on ${JSON.stringify(attentionHash)}`);
  }
  step('the attention door opened DESKTOP-CPH4KB2 on Device → Machine');
  // **A DOOR PUSHES ONCE; A TAB REPLACES; BACK RETURNS TO THE DOOR'S ORIGIN.** The attention door
  // is the cheapest real door on this page, and the tab strip the cheapest switcher.
  if ((await entries()) !== beforeAttention + 1) {
    throw new Error('a machine door did not add exactly one history entry');
  }
  await page
    .getByRole('navigation', { name: 'Machine sections' })
    .getByRole('button', { name: 'Files', exact: true })
    .click();
  await page.waitForFunction(() => location.hash.startsWith('#device/files'), null, { timeout: waitBudget(10_000) });
  if ((await entries()) !== beforeAttention + 1) {
    throw new Error('a Device tab added a history entry');
  }
  await page.evaluate(() => history.back());
  await page.waitForFunction(() => location.hash === '#home', null, { timeout: waitBudget(10_000) });
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  if ((await entries()) !== beforeAttention + 1) {
    throw new Error('Back wrote a new history entry');
  }
  step('a machine door pushed one entry, a tab replaced it, and Back returned to Home');

  // **THE MACHINE RIDES ONLY THE DESTINATIONS SCOPED TO IT.** Activity's window is the selected
  // machine's, so its address names the machine; Home is the fleet's dashboard, so the same
  // selection is not pinned into `#home`. Reloading Activity's address is the same position:
  // with the remembered machine dropped, only the URL can put it back.
  const scopedMachine = await page.evaluate(() => localStorage.getItem('summrise.selected.device'));
  if (!scopedMachine) throw new Error('the Home leg left no selected machine to scope Activity');
  await clickWorkspace('Activity');
  await page.waitForFunction(() => location.hash.startsWith('#activity'), null, { timeout: waitBudget(10_000) });
  const activityAddress = await page.evaluate(() => location.hash);
  const activityMachine = new URLSearchParams(activityAddress.split('?')[1] ?? '').get('machine');
  if (activityMachine !== scopedMachine) {
    throw new Error(
      `Activity's address ${JSON.stringify(activityAddress)} does not name ${scopedMachine}`
    );
  }
  const scopedLabel = (await page.locator('.machine-menu-label').textContent())?.trim();
  if (!scopedLabel) throw new Error('Activity drew no machine label');
  step(`Activity names the selected machine in its address (${activityAddress})`);

  await page.evaluate(() => localStorage.removeItem('summrise.selected.device'));
  await page.reload({ waitUntil: 'domcontentloaded' });
  await page.waitForFunction(
    (label) => document.querySelector('.machine-menu-label')?.textContent?.trim() === label,
    scopedLabel,
    { timeout: waitBudget(10_000) }
  );
  const reloadedAddress = await page.evaluate(() => location.hash);
  if (reloadedAddress !== activityAddress) {
    throw new Error(`reloading Activity moved its address: ${reloadedAddress}`);
  }
  await page.evaluate((id) => localStorage.setItem('summrise.selected.device', id), scopedMachine);
  step(`reloading ${activityAddress} restored ${scopedLabel} from the address alone`);

  await clickWorkspace('Overview');
  await page.waitForFunction(() => location.hash === '#home', null, { timeout: waitBudget(10_000) });
  step("Home stays #home with a machine selected: the fleet page is not one machine's");

  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  // **THE SELECTED MACHINE IS HIGHLIGHTED, AND THE CARD NAMES IT (audit-45 F1).** audit-43 F2 kept
  // the summary down to counts and doors because the row below it already named the machine; the
  // operator's brief is that a section headed "Selected machine" answers at a glance, so the card
  // states the name, `online`, and the build once each — and still repeats no AGE (the row's), no
  // second presence spelling and no third copy of the version elsewhere on the page.
  if ((await page.locator('.home-verdict-line').count()) !== 1) {
    throw new Error('opening a machine hid Home\'s fleet verdict');
  }
  if ((await page.locator('.attention').count()) === 0) {
    throw new Error('opening a machine hid Home\'s Needs attention block');
  }
  if ((await page.locator('.machine-work-card').count()) !== 4) {
    throw new Error('opening a machine hid the Overview machine cards');
  }
  // A3 gives the page and metrics their own declared roles; the fleet verdict is supporting context.
  const headRung = await page.evaluate(() => {
    const title = document.querySelector('.home-page .page-head h1');
    const read = (el) => el ? { size: getComputedStyle(el).fontSize, weight: getComputedStyle(el).fontWeight, line: getComputedStyle(el).lineHeight } : null;
    const verdict = document.querySelector('.home-verdict-line');
    return { title: read(title), verdict: read(verdict), verdictText: verdict?.textContent?.replace(/\s+/g, ' ').trim() ?? '' };
  });
  if (!headRung.title || headRung.title.size !== '28px' || headRung.title.line !== '36px' || headRung.title.weight !== '650') throw new Error(`Wrong A3 Overview title ${JSON.stringify(headRung)}`);
  if (headRung.verdictText !== '3 online · 1 offline · 4 needing attention · 4 machines') throw new Error(`Overview verdict misstates the actual fleet ${JSON.stringify(headRung)}`);
  if (!headRung.verdict || headRung.verdict.size !== '14px') throw new Error('Fleet verdict lost its status-line rung');
  step('Overview uses page28/36 over one 14 px verdict line with four truthful fleet totals');

  // **THE PAGE PAINTS FROM THE TOKEN PALETTE, AND FROM NOTHING ELSE (rules 1 and 6, the hundred-and-sixty-second list).**
  // Measured live 2026-11-12 at 1440 in both themes: Home drew **5** text inks and Activity **6**, and every one of them is a
  // token (`--ink`, `--muted`, `--faint`, `--danger`, `--warn`, `--accent-on-soft`, `--accent-fg`). A palette rule that is only
  // written down is a rule that a `#8a2be2` can break in one line; this reads the resolved computed colours, so a literal is a
  // failure by name.
  const palette = await page.evaluate(() => {
    const probe = document.createElement('span');
    probe.style.display = 'none';
    document.body.appendChild(probe);
    const names = ['--ink', '--muted', '--faint', '--ok', '--danger', '--warn', '--accent', '--accent-on-soft', '--accent-fg'];
    const allowed = new Set();
    for (const name of names) {
      probe.style.color = `var(${name})`;
      const value = getComputedStyle(probe).color;
      if (value && !value.includes('var(')) allowed.add(value);
    }
    probe.remove();
    const seen = new Map();
    for (const element of document.querySelectorAll('main *')) {
      if (element.children.length > 0) continue;
      if (!(element.textContent ?? '').trim()) continue;
      const colour = getComputedStyle(element).color;
      seen.set(colour, (seen.get(colour) ?? 0) + 1);
    }
    const stray = [...seen.keys()].filter((colour) => !allowed.has(colour));
    return { allowed: [...allowed].sort(), inks: [...seen.keys()].sort(), stray };
  });
  if (palette.allowed.length < 6) {
    throw new Error(`the palette probe resolved only ${palette.allowed.length} tokens: ${JSON.stringify(palette)}`);
  }
  if (palette.stray.length > 0) {
    throw new Error(
      `Home paints text in colours that are not tokens: ${JSON.stringify(palette.stray)} (allowed ${JSON.stringify(palette.allowed)})`
    );
  }
  step(`Home's ${palette.inks.length} text inks are all tokens`);

  // **ICONS ARE FEW AND NEVER ALONE (rule 17, the hundred-and-sixty-ninth list).** Measured live 2026-11-12 at 1440: Home and
  // Activity draw **5** `<svg>` elements and Device **6** — the rail's three, the wordmark, and a chevron — of which every one is
  // either `aria-hidden` or inside a control that carries text. The cap is the rule: an icon set that grows by one per round is
  // how a product ends up with forty glyphs nobody named, and an icon that is neither hidden nor labelled is a button screen
  // readers cannot name.
  const icons = await page.evaluate(() => {
    const all = [...document.querySelectorAll('svg')];
    const labelled = (svg) => {
      const control = svg.closest('button, a, summary, [role="button"]');
      const text = (control?.textContent ?? '').trim();
      const name =
        svg.getAttribute('aria-label') ||
        control?.getAttribute('aria-label') ||
        control?.getAttribute('title') ||
        '';
      return text !== '' || name !== '';
    };
    return {
      total: all.length,
      unlabelled: all
        .filter((svg) => !svg.closest('[aria-hidden="true"]') && !labelled(svg))
        .map((svg) => svg.parentElement?.className?.toString?.() ?? '')
    };
  });
  if (icons.total === 0) throw new Error('The A3 navigation and machine cards have no rendered icon evidence');
  if (icons.unlabelled.length > 0) {
    throw new Error(`Home draws icons that are neither hidden nor labelled: ${JSON.stringify(icons.unlabelled)}`);
  }
  step(`Home's ${icons.total} icons are hidden or labelled, and there are no more`);

  // **THE SELECTED MACHINE IS ONE HIGHLIGHT, NOT A SECOND CARD.** The summary card was the same
  // machine stated a third time (topbar, highlighted row, card); ia-audit judged it a duplicate of
  // Device > Overview and the home-first-screen lane deleted it. What stays is the single highlight
  // and the topbar's own presence word.
  const selectedHome = await page.evaluate(() => {
    const current = document.querySelector('.machine-work-card.is-current');
    const menuState = document.querySelector('.machine-menu-state');
    return {
      currentRows: document.querySelectorAll('.machine-work-card.is-current').length,
      currentName: current?.querySelector('h3')?.textContent?.trim() ?? '',
      summary: document.querySelectorAll('.machine-summary').length,
      menuState: menuState?.textContent?.trim() ?? ''
    };
  });
  if (selectedHome.summary !== 0) throw new Error('Home still draws the duplicate selected-machine card');
  if (selectedHome.currentRows !== 1 || selectedHome.currentName !== 'DESKTOP-CPH4KB2') {
    throw new Error(`the selected row read ${JSON.stringify(selectedHome)}`);
  }
  if (selectedHome.menuState !== 'online') {
    throw new Error(`the topbar's presence word read ${JSON.stringify(selectedHome.menuState)}`);
  }
  step(
    `the selected machine is highlighted once ("${selectedHome.currentName}") with no second summary card; the topbar says "online"`
  );

  // The summary's Open door lands on the Device's landing tab. There is no separate
  // "at a glance" page to land on any more: the machine's page IS its tab.
  await page
    .locator('.machine-work-card.is-current')
    .getByRole('button', { name: 'Open DESKTOP-CPH4KB2' })
    .click();
  // The machine rides the fragment as `?machine=` (the one address writer): the door's position
  // is the part before it, read here exactly as the attention door above reads its own.
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/terminal', null, { timeout: waitBudget(10_000) });
  const summaryHash = await page.evaluate(() => window.location.hash);
  if (summaryHash.split('?')[0] !== '#device/terminal') {
    throw new Error(`the summary's Open door landed on ${JSON.stringify(summaryHash)}`);
  }
  step('the summary door opened DESKTOP-CPH4KB2 on Device → Terminal');

  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **THE BUILT PAGE DRAWS THE SCALES, NOT JUST THE SHEET THAT DECLARES THEM (the twenty-sixth
  // list, item 7).** Every rule below was enforced in `tokens.rs` against `app.css`'s source, and
  // three of the defects this round fixed were invisible to that gate because a literal can be
  // checked in the file while the RENDERED value comes from a var() chain, a media query or a
  // container query. So this leg reads what the browser actually paints, on Home and on Activity,
  // at 1440 and at 390, and fails if a rendered family leaves its scale.
  //
  // Measured on the live page (0.3.273-ux114) before writing this: radii `6/8/10/14/999px` on Home
  // and `6/8/999px` on Activity, two shadow shapes, seven type sizes at 10-22 px, four weights,
  // and 15-22 distinct spacing values at each width.
  const scalePass = async (label) => {
    const measured = await page.evaluate(() => {
      const main = document.querySelector('main');
      const radii = new Set();
      const shadows = new Set();
      const sizes = new Set();
      const weights = new Set();
      const spacings = new Set();
      for (const element of main.querySelectorAll('*')) {
        const style = getComputedStyle(element);
        for (const part of (style.borderRadius || '').split(' ')) {
          if (part && !part.startsWith('0')) radii.add(part);
        }
        if (style.boxShadow !== 'none') shadows.add(style.boxShadow);
        if (element.children.length === 0 && (element.textContent ?? '').trim()) {
          sizes.add(style.fontSize);
          weights.add(style.fontWeight);
        }
        for (const side of ['Top', 'Right', 'Bottom', 'Left']) {
          const value = style[`padding${side}`];
          if (value && value !== '0px' && !value.includes('calc')) spacings.add(value);
          const margin = style[`margin${side}`];
          if (margin && margin !== '0px' && !margin.includes('calc')) spacings.add(margin);
        }
        for (const prop of ['rowGap', 'columnGap']) {
          const value = style[prop];
          if (value && value !== '0px' && !value.includes('calc')) spacings.add(value);
        }
      }
      return {
        radii: [...radii].sort(),
        shadowCount: shadows.size,
        sizes: [...sizes].sort(),
        weights: [...weights].sort(),
        spacingCount: spacings.size
      };
    });
    // The five canonical radii, and nothing else: `--radius-xs/sm2/sm/radius/lg/pill`.
    const allowedRadii = new Set(['6px', '8px', '10px', '12px', '16px', '20px', '999px']);
    const strayRadii = measured.radii.filter((value) => !allowedRadii.has(value));
    if (strayRadii.length > 0) {
      throw new Error(`${label} draws radii outside the scale: ${JSON.stringify(strayRadii)}`);
    }
    // A3 declares six readable type roles, with a separate metric and display weight.
    const allowedSizes = new Set(['12px', '13px', '14px', '18px', '28px', '32px']);
    const straySizes = measured.sizes.filter((value) => !allowedSizes.has(value));
    if (straySizes.length > 0) {
      throw new Error(`${label} draws type sizes outside the scale: ${JSON.stringify(straySizes)}`);
    }
    // Four weights, no more.
    const allowedWeights = new Set(['400', '500', '600', '650', '700']);
    const strayWeights = measured.weights.filter((value) => !allowedWeights.has(value));
    if (strayWeights.length > 0) {
      throw new Error(`${label} draws font weights outside the family: ${JSON.stringify(strayWeights)}`);
    }
    // One elevation family plus rings: the count is a family size, not a per-element tally.
    if (measured.shadowCount > 6) {
      throw new Error(`${label} draws ${measured.shadowCount} distinct shadows`);
    }
    return { label, ...measured };
  };

  // A3's overview is a main/aside dashboard of machine work cards, not a roster stack. The
  // installer strip that used to anchor this read lives on Access now, and the four metric cards
  // are one verdict line, so the frame is read from that line.
  await page.locator('.home-verdict-line').waitFor({ timeout: waitBudget(10_000) });
  const frame = await page.evaluate(() => {
    const page = document.querySelector('.home-page'), main = document.querySelector('.dashboard-main'), aside = document.querySelector('.dashboard-aside');
    if (!page || !main || !aside) return null;
    const cs = getComputedStyle(page), a = main.getBoundingClientRect(), b = aside.getBoundingClientRect();
    return { width: page.getBoundingClientRect().width, padding: cs.padding, gap: cs.rowGap,
      primaryBeforeAside: main.compareDocumentPosition(aside) & Node.DOCUMENT_POSITION_FOLLOWING,
      separatePlanes: a.right <= b.left + 1 && a.width > b.width && Math.abs(a.top - b.top) < 2,
      verdict: page.querySelectorAll('.home-verdict-line').length, cards: page.querySelectorAll('.machine-work-card').length,
      inventory: page.querySelectorAll('table.fleet-table').length,
      setup: page.querySelectorAll('.home-setup').length,
      regions: ['.attention', '.home-recent-context'].map((selector) => ({ selector, count: page.querySelectorAll(selector).length })) };
  });
  if (!frame || frame.width > 1441 || frame.padding !== '32px' || frame.gap !== '24px') throw new Error(`Wrong A3 overview frame ${JSON.stringify(frame)}`);
  if (!frame.primaryBeforeAside || !frame.separatePlanes || frame.verdict !== 1 || frame.cards !== 4 || frame.inventory !== 0 || frame.setup !== 0 || frame.regions.some((region) => region.count !== 1)) throw new Error(`Overview lost its machines/aside/recent hierarchy ${JSON.stringify(frame)}`);
  step('Overview has one verdict line, four work cards, a compact supporting aside and separate recent work; inventory and setup live elsewhere');

  // **THE FIRST-SCREEN BUDGET IS MEASURED, NOT ARGUED (the design constitution's C4/C5 and the
  // interaction budget).** At 1280x800: at most four visual blocks, at most twelve visible
  // controls, and exactly one `.primary`. The elements are the page's own regions and its real
  // controls, so a card that grows a second button or an aside that comes back is a failure here.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.waitForTimeout(waitBudget(200));
  const budget = await page.evaluate(() => {
    const vh = innerHeight, vw = innerWidth;
    const rect = (el) => el.getBoundingClientRect();
    const inFirst = (el) => {
      const r = rect(el);
      return r.width > 0 && r.height > 0 && r.top < vh && r.bottom > 0 && r.left < vw && r.right > 0;
    };
    const startsInFirst = (el) => {
      const r = rect(el);
      return r.height > 0 && r.top >= 0 && r.top < vh;
    };
    const blocks = ['.home-fleet-summary', '.home-machines', '.attention', '.home-recent-context', '.first-run']
      .flatMap((selector) => [...document.querySelectorAll(selector)])
      .filter(startsInFirst)
      .map((el) => el.className.toString().split(' ')[0]);
    const interactions = [...document.querySelectorAll('main button, main a[href], main input, main summary, main select, main textarea')]
      .filter((el) => !el.disabled && inFirst(el) && getComputedStyle(el).visibility !== 'hidden');
    const primary = [...document.querySelectorAll('main .primary')].filter(inFirst);
    return {
      blocks,
      interactions: interactions.length,
      primary: primary.length,
      primaryNames: primary.map((el) => el.textContent.trim())
    };
  });
  if (budget.blocks.length > 4) throw new Error(`Home's first screen draws ${budget.blocks.length} blocks: ${JSON.stringify(budget.blocks)}`);
  if (budget.interactions > 12) throw new Error(`Home's first screen draws ${budget.interactions} interactions`);
  if (budget.primary !== 1) throw new Error(`Home's first screen draws ${budget.primary} primary actions: ${JSON.stringify(budget.primaryNames)}`);
  step(`Home's first screen at 1280x800: ${budget.blocks.length} blocks (${budget.blocks.join(', ')}), ${budget.interactions} interactions, ${budget.primary} primary ("${budget.primaryNames.join(' / ')}")`);
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(150));

  const homeScale = await scalePass('Home at 1440');
  step(
    `Home at 1440 draws the scales: radii ${homeScale.radii.join('/')}, ${homeScale.sizes.length} type ` +
      `sizes, weights ${homeScale.weights.join('/')}, ${homeScale.shadowCount} shadows, ` +
      `${homeScale.spacingCount} spacing values`
  );

  await clickWorkspace('Activity');
  await page.getByRole('heading', { name: 'Activity', exact: true }).waitFor({ timeout: waitBudget(10_000) });
  // **THE PAGE RHYTHM IS THE CONTRACT'S, ON EVERY PAGE (the forty-first list).** The frame leg above
  // measures HOME. Activity carried `gap: 16px` — a fourth rhythm, after the `22px` the previous audit
  // removed from Home and Overview — and no leg had ever looked at the second page's rhythm, which is
  // exactly why it survived. Read the rendered gap on the page that is open, not on the one that was.
  const activityFrame = await page.evaluate(() => {
    const page_ = document.querySelector('.page');
    const head = page_?.querySelector('.page-head');
    const firstBlock = head?.nextElementSibling;
    const style = page_ ? getComputedStyle(page_) : null;
    return page_ && style && firstBlock
      ? {
          gap: style.rowGap,
          headToFirst: Math.round(firstBlock.getBoundingClientRect().y - head.getBoundingClientRect().bottom)
        }
      : null;
  });
  if (activityFrame === null) throw new Error('Activity draws no .page');
  if (activityFrame.gap !== frame.gap) {
    throw new Error(
      `Activity's rhythm is ${activityFrame.gap}, the contract's (and Home's) is ${frame.gap}`
    );
  }
  if (activityFrame.headToFirst !== 24) {
    throw new Error(
      `Activity's head sits ${activityFrame.headToFirst} px above its first block, the page's 24`
    );
  }
  step(
    `Activity draws the page's own rhythm: ${activityFrame.gap} gap and ${activityFrame.headToFirst} ` +
      `px between its head and its record — the same as Home`
  );
  // **TWO COUNTS, TWO INTERVALS, AND THE PAGE SAYS WHICH EACH IS (the forty-third list).** Measured
  // live at 19:48: the header read `Today: 206 client calls, 21 failed` over `629 client calls in this
  // window · spanning 12 h 15 m` — both true, and 629 > 206 because the window starts at 07:33 and
  // never crosses midnight. A reader comparing them could only conclude one was wrong. The bar now
  // names its START; this leg refuses a bar that names only its length, because a length cannot
  // reconcile two counts that cover different intervals.
  // A previous leg left Activity scoped to one machine (it clicked that machine's chip), and a
  // NARROWED count withholds the span by design — the span belongs to the read, and the read is not
  // what the reader is looking at. Measure the UNNARROWED page: it is the one that has to reconcile
  // a day count with a window count.
  const allMachines = page.getByRole('button', { name: 'All machines', exact: true });
  if ((await allMachines.count()) > 0) {
    await allMachines.first().click();
    await page.waitForTimeout(waitBudget(1600));
  }
  // **TWO COUNTS, TWO INTERVALS, COMPARED AS NUMBERS (the forty-fifth list).** The day's line and the
  // window's count each carry `data-interval-from` / `data-interval-to`. This leg reads them and
  // asserts what the prose can only claim: the window's interval is a real span, the day's interval
  // begins at the cut the answer published, and the window is not silently asserting itself to be the
  // day. A page that named its intervals only in English could not be checked this way at all.
  const intervals = await page.evaluate(() => {
    const read = (selector) => {
      const element = document.querySelector(selector);
      if (element === null) return null;
      return {
        kind: element.getAttribute('data-interval-kind'),
        from: Number(element.getAttribute('data-interval-from') ?? '0'),
        to: Number(element.getAttribute('data-interval-to') ?? '0'),
        text: (element.textContent ?? '').trim().slice(0, 60)
      };
    };
    return { day: read('.activity-today'), window: read('#timeline-clients-window') };
  });
  if (intervals.day === null || intervals.window === null) {
    throw new Error(`Activity does not carry both intervals as data: ${JSON.stringify(intervals)}`);
  }
  if (intervals.day.kind !== 'day' || intervals.window.kind !== 'window') {
    throw new Error(`the intervals are not labelled: ${JSON.stringify(intervals)}`);
  }
  if (!(intervals.day.from > 0)) {
    throw new Error(`the day's interval has no start: ${JSON.stringify(intervals.day)}`);
  }
  if (!(intervals.window.from > 0 && intervals.window.to > intervals.window.from)) {
    throw new Error(`the window's interval is not a span: ${JSON.stringify(intervals.window)}`);
  }
  // **THE WINDOW MAY START BEFORE THE DAY'S CUT, AND THAT IS THE POINT.**
  //
  // This leg first asserted the opposite — "a fetched window cannot begin before the day it is drawn
  // inside" — and the live check on `0.3.273-ux154` disproved it in one read: the day's cut was
  // `2026-11-09T16:00Z` while the window ran `07:58Z → 21:36Z`. The window is a 1,000-LINE slice that
  // slides; it is not a day, and when the read crosses midnight it does begin before the day's cut.
  // That is precisely why the two counts are different intervals, and why each now names its own.
  //
  // So the leg asserts what is TRUE and CHECKABLE: both intervals exist and are labelled, the day's
  // interval begins at the cut the answer published, and the window is a real span. Whether they
  // coincide is the reader's question, and the page answers it in prose (the day says `Today`, the
  // window says `from HH:MM`).
  const publishedCut = await page.evaluate(async () => {
    const day = await fetch('/audit/day', { credentials: 'include' }).then((r) => r.json());
    return day.day_start_ms ?? null;
  });
  if (publishedCut === null) {
    throw new Error('the day answer does not name the midnight it cut at');
  }
  if (intervals.day.from !== publishedCut) {
    throw new Error(
      `the day line's interval (${intervals.day.from}) is not the answer's cut (${publishedCut})`
    );
  }
  step(
    `the two counts carry their intervals as data: day from ` +
      `${new Date(intervals.day.from).toISOString()} (the answer's cut), window ` +
      `${new Date(intervals.window.from).toISOString()} → ${new Date(intervals.window.to).toISOString()}` +
      (intervals.window.from < intervals.day.from
        ? ' — the window crosses the cut, so the two counts are two intervals'
        : '')
  );
  const activityCounts = await page.evaluate(() => {
    const day = document.querySelector('.activity-today');
    // THE CONTROL'S OWN DESCRIPTION, not a text sweep of the page: a sweep picks up the whole
    // document's text and reads as if the sentence were one unbroken run of every label on it.
    const control = [...document.querySelectorAll('button[aria-describedby]')].find((button) =>
      /in the loaded window/.test(
        document.getElementById(button.getAttribute('aria-describedby') ?? '')?.textContent ?? ''
      )
    );
    const described = control
      ? (document.getElementById(control.getAttribute('aria-describedby') ?? '')?.textContent ?? '')
          .trim()
      : null;
    return {
      day: day ? (day.textContent ?? '').trim() : null,
      bar: described
    };
  });
  if (activityCounts.day === null || activityCounts.bar === null) {
    throw new Error(`Activity draws one number without the other: ${JSON.stringify(activityCounts)}`);
  }
  // ux-copy-audit.md:47 (#18) names the day interval "Today (00:00–now)"; #8 (line 42) and
  // #13 (line 50) settle one noun ("call") and one scope ("the loaded window") for the count.
  // Keep the interval/start assertions strict; only the approved copy changes.
  if (!/^Today \(00:00–now\):/i.test(activityCounts.day)) {
    throw new Error(`the day line does not name its interval: "${activityCounts.day}"`);
  }
  if (!/ in the loaded window \u00b7 from \d/i.test(activityCounts.bar)) {
    throw new Error(
      `the window's count names only its length, not where it starts: "${activityCounts.bar}"`
    );
  }
  step(
    `the day and the window name their own intervals: "${activityCounts.day}" over ` +
      `"${activityCounts.bar.slice(0, 70)}"`
  );
  // **THE LABELS CUT WHERE THE COUNT CUT (the forty-fourth list).** Measured from a browser set to
  // `America/New_York` (midnight 05:00Z): the page drew the `Today` label over rows from 07:48Z while
  // the day line above it had counted from 00:00Z. The answer now names `day_start_ms`; this leg
  // reads it and refuses a `Today` label whose first row is before the cut.
  // **A BROWSER IS NOT THE CONSOLE HOST, AND THIS LEG CANNOT PRETEND OTHERWISE.** `playwright-core`'s
  // `Page` has no `emulateTimezone` (the Context does, and this run has one page), and re-zoning the
  // whole run broke another leg's sentence (`Today 4 client calls · last 15:31`). So this leg proves
  // what it can see from here — that the answer NAMES its midnight and that the label does not start
  // before it — and the zone-independence itself is proved by the unit test that sets the cut
  // explicitly (`groups its days at the midnight the count used, not the browser's`), which fails on
  // the browser's day with no zone involved. The honest summary of this leg's reach is in its name.
  const dayCut = await page.evaluate(async () => {
    const day = await fetch('/audit/day', { credentials: 'include' }).then((r) => r.json());
    const label = [...document.querySelectorAll('.timeline-day-label')]
      .map((element) => (element.textContent ?? '').trim())
      .find((text) => text === 'Today') ?? null;
    // The first day section's own clock: the rows inside it hold a `<time>` whose text is the
    // record's stamp, and the section's ISO date is the row's own moment.
    const firstDay = document.querySelector('.timeline-day');
    const firstStamp = firstDay?.querySelector('time')?.getAttribute('datetime') ?? null;
    const browserMidnight = new Date();
    browserMidnight.setHours(0, 0, 0, 0);
    return {
      dayStartMs: day.day_start_ms ?? null,
      dayLabel: label,
      firstRowTs: firstStamp === null ? null : new Date(firstStamp).getTime(),
      browserZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
      browserMidnightMs: browserMidnight.getTime()
    };
  });
  if (dayCut.dayStartMs === null) {
    throw new Error('the day answer does not name the midnight it cut at');
  }
  if (dayCut.dayLabel === null) {
    throw new Error('Activity draws no Today label to check');
  }
  if (dayCut.firstRowTs !== null && dayCut.firstRowTs < dayCut.dayStartMs) {
    throw new Error(
      `the Today label sits over a row from before the cut: ${JSON.stringify(dayCut)}`
    );
  }
  step(
    `the day names its midnight (${new Date(dayCut.dayStartMs).toISOString()}) and the Today label ` +
      `starts at or after it; this browser's own day began ` +
      `${Math.round((dayCut.browserMidnightMs - dayCut.dayStartMs) / 3_600_000)} h later, and the ` +
      `zone-independence is the unit test's`
  );
  const activityScale = await scalePass('Activity at 1440');
  step(
    `Activity at 1440 draws the scales: radii ${activityScale.radii.join('/')}, ` +
      `${activityScale.sizes.length} type sizes, ${activityScale.shadowCount} shadows`
  );
  // The phone draws the same families: the container queries change the SHAPE of a row, never the
  // scale a value is drawn from.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(500));
  // **THE PHONE'S PAGE IS THE CONTRACT'S TOO (the forty-second list).** Two overrides drew it at
  // 16 px padding and 16 px gap (`var(--sp-4)`), and a third drew `18px 16px 32px` — a THIRD phone
  // padding, after the frame's 24. The narrower surface cannot hold a larger rhythm than the wider
  // one: the built panel draws 24 px at 380 on a 297 px column, in a window with LESS room (its rail
  // takes 52 px; the console's rail is a bottom bar and takes none). The frame supplies it at every
  // width, and this leg reads it on the rendered phone.
  const phoneFrame = await page.evaluate(() => {
    const page_ = document.querySelector('.page');
    if (!page_) return null;
    const style = getComputedStyle(page_);
    return {
      pad: style.paddingLeft,
      gap: style.rowGap,
      width: Math.round(page_.getBoundingClientRect().width)
    };
  });
  if (phoneFrame === null) throw new Error('the phone draws no .page');
  // **THE PHONE'S INSET IS A STEP, NOT THE DESK'S NUMBER (the hundred-and-ninth list).** This leg asserted 24 at
  // 390 — the desk's inset — which is why the console spent **12%** of a 390 px window on chrome where the panel,
  // which steps at 639, spends 21% . **The step is the contract's own**: the atom's `space.scale` has no 24 below
  // the desk either, and `--sp-3-5` (14) is the step the panel already drew. **One number, both frames.**
  if (phoneFrame.pad !== '16px') {
    throw new Error(`the phone's page padding is ${phoneFrame.pad}, the A3 phone inset is 16px`);
  }
  if (phoneFrame.gap !== '24px') {
    throw new Error(`the phone's page rhythm is ${phoneFrame.gap}, the contract says 24px`);
  }
  step(
    `the phone's page is the contract's: ${phoneFrame.pad} padding and ${phoneFrame.gap} rhythm ` +
      `on a ${phoneFrame.width} px column`
  );
  const homeScale390 = await scalePass('Home at 390');
  step(
    `Home at 390 draws the scales: radii ${homeScale390.radii.join('/')}, ` +
      `${homeScale390.sizes.length} type sizes, weights ${homeScale390.weights.join('/')}, ` +
      `${homeScale390.spacingCount} spacing values`
  );
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(500));
  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **THE ROW'S NAME IS A DOOR (audit-43 F1).** It used to call `choose` and leave the page on
  // #home; the press now opens the machine's own page on its landing tab, Terminal.
  await page.getByRole('button', { name: /^Open DESKTOP-9VH92BJ/ }).click();
  // The machine rides the fragment as `?machine=` (the one address writer): the door's position
  // is the part before it.
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/terminal', null, { timeout: waitBudget(10_000) });
  const rowHash = await page.evaluate(() => window.location.hash);
  if (rowHash.split('?')[0] !== '#device/terminal') {
    throw new Error(`the fleet row's door landed on ${JSON.stringify(rowHash)}`);
  }
  step('the fleet row opened DESKTOP-9VH92BJ on Device → Terminal; the machine\'s own live page');


  // The Now band lived on Overview. The frames are still pushed for the pages that watch the
  // live feed, but nothing here waits for a band that no longer exists.
  pushEvent('started', {
    started: {
      device_id: DEVICE.id,
      tool: 'runs.exec',
      id: 'gate-call-in-flight',
      at_ms: NOW - 72_000
    },
    caller: 'client'
  });
  pushEvent('finished', { finished: { id: 'gate-call-in-flight' } });
  // RECOVERY CASE (Task 9): the runs.exec above lost its answer. The device eventually answered
  // with `state:"unknown"`. The Runs leg below presses the bounded "Check status" once.
  pushEvent('finished', {
    finished: {
      id: 'gate-uncertain-run',
      tool: 'runs.exec',
      ok: true,
      status: 200,
      error_kind: 'unknown_result',
      outcome: 'not confirmed'
    }
  });

  await page.getByRole('button', { name: 'Terminal', exact: true }).click();
  await page.locator('.terminal-page:not([hidden]) .terminal-workspace').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  step('opened Device → Terminal with a session-scoped grant');

  // New session is the default shell now; the connect dialog is for SSH/serial and deep links.
  await page.getByRole('button', { name: 'New session' }).click();
  await page.locator('.term-host .xterm').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  const firstSession = `gate-pty-${state.created}`;
  step('opened one pty; xterm mounted');

  // The card reads the console's live activity. A page that never opened `/events` would make the
  // evidence leg below pass on nothing, so the stream is a precondition, not a detail.
  if (eventStreams.size === 0) throw new Error('the page never opened its activity stream');
  await page.locator('.term-host .xterm').click();
  // **THE SPLIT IS CONSTRUCTED, NOT TIMED.** Type the whole line while the first write's answer
  // is held: the first chunk leaves at once and the rest queues behind it in the page's own
  // batcher. The hold is released when every key has been dispatched, so the split is the page's
  // and never a race against how fast the host delivers keys. (`keyboard.type` cannot wait for the
  // echo here: the host's echo of the marker only exists once the rest of the line has left, and
  // that write only leaves when the held answer lands.)
  try {
    await page.keyboard.type(MARKER, { delay: 15 });
  } finally {
    releaseHeldWrite();
  }
  // The remainder leaves as the next write once the held answer lands; wait for it to reach the
  // mock before reading the fixture's counters (its arrival, not a timer, is the signal), then for
  // the marker's echo to come back down the open terminal stream.
  if (!(await waitForCondition(() => state.writes.includes(MARKER), { timeout: 10_000 }))) {
    throw new Error('the marker never reached terminal.write after the first answer was released');
  }
  await page.waitForFunction(
    (marker) => document.querySelector('.term-host .xterm-rows')?.textContent?.includes(marker) ?? false,
    MARKER,
    { timeout: waitBudget(10_000) }
  );
  if (!state.streamOpened) throw new Error('the page never subscribed to the terminal stream');
  step('typed a marker; it reached terminal.write and returned down the open stream');

  // **THE CARD JOINS ONE LINE'S WRITES.** The first write's answer was held until the whole line
  // was typed, so the page's batcher split the marker into the first chunk and the rest; each call
  // published its own evidence, stamped as one burst. The card must draw the line, not the newest
  // batch — the measured 1440 card read `cho audit37-terminal` for the same split. One write would
  // prove nothing, so it is a refusal, not a pass.
  if (state.writeCalls < 2) {
    throw new Error(
      `the page sent ${state.writeCalls} write(s); the split line this leg reads was not produced`
    );
  }
  try {
    await page.waitForFunction(
      (marker) => document.querySelector('.session-card-input')?.textContent === marker,
      MARKER,
      { timeout: waitBudget(5_000) }
    );
  } catch {
    const shown = await page
      .locator('.session-card-input')
      .textContent()
      .catch(() => null);
    throw new Error(
      `the session card showed ${JSON.stringify(shown)} for a line typed in ` +
        `${state.writeCalls} writes, not ${JSON.stringify(MARKER)}`
    );
  }
  step('the session card joined the line’s writes instead of showing the newest batch');

  // **THE SESSION'S ACTIVITY SITS BESIDE ITS TERMINAL.** The console's live window is machine-wide;
  // the rail must narrow it to this tab's session, name the console's own write You, and show the
  // command the person typed. A second frame from a client token on this machine proves the actor
  // label is the token's name, not a guess at who is on the other end.
  const rail = page.locator('.activity-rail');
  await rail.waitFor({ timeout: waitBudget(10_000) });
  await rail.getByText('You', { exact: true }).first().waitFor({ timeout: waitBudget(10_000) });
  await page.waitForFunction(
    (marker) =>
      [...document.querySelectorAll('.activity-rail .activity-card-title')].some(
        (node) => node.textContent === marker
      ),
    MARKER,
    { timeout: waitBudget(5_000) }
  );
  const railAt1280 = await rail.boundingBox();
  if (!railAt1280 || railAt1280.width < 300) {
    throw new Error(`the activity rail measured ${JSON.stringify(railAt1280)} at 1280`);
  }
  step(`the activity rail sits beside the xterm for the active session (You + ${MARKER})`);

  // **THE FIRST SCREEN IS BUDGETED (C3/C4/C5).** With one session attached at 1280×800 the
  // terminal page must answer "where am I, what is running, what can I do" inside four visual
  // blocks, twelve visible interactions and one accent. The blocks are this page's own regions,
  // not the Device shell's header/tab strip (that chrome belongs to every tab equally), and the
  // interactions are the ones a finger could reach without scrolling.
  const terminalFirstScreen = async () => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.waitForTimeout(waitBudget(300));
    const measured = await page.evaluate(() => {
      const root = document.querySelector('.terminal-workspace');
      if (!root) return null;
      const view = { top: 0, left: 0, bottom: innerHeight, right: innerWidth };
      const visible = (element) => {
        const rect = element.getBoundingClientRect();
        const style = getComputedStyle(element);
        return rect.width > 0 && rect.height > 0 && style.visibility !== 'hidden' &&
          style.display !== 'none' && element.checkVisibility({ checkVisibilityCSS: true }) &&
          rect.bottom > view.top && rect.top < view.bottom &&
          rect.right > view.left && rect.left < view.right;
      };
      const blocks = [
        ':scope > .page-head',
        ':scope > .terminal-layout > .terminal-session-nav',
        ':scope > .terminal-layout > .terminal-main-pane > .terminal-bar',
        ':scope > .terminal-layout > .terminal-main-pane > .terminal-stage > .terminal-screens',
        ':scope > .terminal-layout > .terminal-main-pane > .terminal-stage > .terminal-context > .activity-rail',
        ':scope > .terminal-layout > .terminal-main-pane > .find-bar',
        ':scope > .terminal-layout > .terminal-main-pane > .terminal-fault'
      ].flatMap((selector) => [...root.querySelectorAll(selector)])
        .filter(visible)
        .map((element) => (element.className || element.tagName).toString().split(' ')[0]);
      const interactions = [...root.querySelectorAll('button, a[href], input, select, textarea, summary, [role="tab"]')]
        .filter(visible)
        .filter((element) => (element.getAttribute('aria-hidden') ?? 'false') !== 'true')
        .map((element) => (element.getAttribute('aria-label') || element.textContent || element.tagName)
          .trim().replace(/\s+/g, ' ').slice(0, 28));
      const primary = [...root.querySelectorAll('.primary')]
        .filter(visible)
        .map((element) => (element.textContent || '').trim().slice(0, 28));
      const duplicateTitle = [...root.querySelectorAll('h1, h2, h3')]
        .filter(visible)
        .map((element) => (element.textContent || '').trim())
        .filter((text) => text === 'Terminal');
      return { blocks, interactions, primary, duplicateTitle };
    });
    await page.setViewportSize({ width: 1280, height: 900 });
    await page.waitForTimeout(waitBudget(200));
    return measured;
  };
  const firstScreen = await terminalFirstScreen();
  if (!firstScreen) throw new Error('the terminal first screen did not render');
  step(
    `the terminal first screen at 1280×800 is ${firstScreen.blocks.length} block(s) ` +
      `[${firstScreen.blocks.join(', ')}], ${firstScreen.interactions.length} interaction(s) ` +
      `[${firstScreen.interactions.join(' | ')}], ${firstScreen.primary.length} accent(s) ` +
      `[${firstScreen.primary.join(', ')}]; ${state.screenReads} terminal.screen read(s)`
  );
  if (firstScreen.blocks.length > 4) {
    throw new Error(`the terminal first screen drew ${firstScreen.blocks.length} blocks: ${firstScreen.blocks.join(', ')}`);
  }
  if (firstScreen.interactions.length > 12) {
    throw new Error(`the terminal first screen offered ${firstScreen.interactions.length} interactions: ${firstScreen.interactions.join(' | ')}`);
  }
  if (firstScreen.primary.length !== 1) {
    throw new Error(`the terminal first screen has ${firstScreen.primary.length} accents: ${firstScreen.primary.join(', ')}`);
  }
  if (firstScreen.blocks.includes('page-head') || firstScreen.duplicateTitle.length) {
    throw new Error(`the terminal page repeats the Device tab's title: ${JSON.stringify({ blocks: firstScreen.blocks, duplicateTitle: firstScreen.duplicateTitle })}`);
  }

  // **THE SNAPSHOT IS ONE DISCLOSURE AWAY.** A closed card reads nothing; opening it is the device
  // call, exactly once, and the panel it draws is the session's own screen.
  const screenDisclosure = page.locator('.session-card-screen > summary');
  if ((await screenDisclosure.count()) !== 1) throw new Error('the session card has no single screen disclosure');
  const readsBefore = state.screenReads;
  await screenDisclosure.click();
  await page.locator('.session-card-screen .session-screen').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  if (state.screenReads !== readsBefore + 1) {
    throw new Error(`opening the screen disclosure made ${state.screenReads - readsBefore} terminal.screen read(s), not 1`);
  }
  await screenDisclosure.click();
  step('the session screen is read once when its disclosure opens, never while it stays closed');

  pushEvent('activity', {
    // The other actor's row is part of this burst too: stamped 2 ms after the console's writes so
    // the card and rail must keep the actors apart by identity, not by a clock gap the host opened.
    ts_ms: writeBurstAt === null ? Date.now() : writeBurstAt + 2,
    kind: 'mcp',
    device_id: DEVICE.id,
    status: 200,
    tool: 'terminal.write',
    caller: 'client',
    token_id: 'gate-token-on-gate-device',
    live: true,
    sentence: LIVE_CLIENT_TEXT,
    evidence: { session: firstSession, input: 'npm test -- --run' }
  });
  // The frame above is a real live client row in the window Activity reads later in this run, so
  // the count that window states has one more client call than the fixture alone.
  ALL_CLIENT += 1;
  await rail.getByText('gate-laptop', { exact: true }).waitFor({ timeout: waitBudget(10_000) });
  await page.waitForFunction(
    () =>
      [...document.querySelectorAll('.activity-rail .activity-card-title')].some(
        (node) => node.textContent === 'npm test -- --run'
      ),
    undefined,
    { timeout: waitBudget(5_000) }
  );
  const jumpButtons = await rail.getByRole('button', { name: 'Show in terminal' }).count();
  if (jumpButtons < 2) {
    throw new Error(`the rail offered ${jumpButtons} jump button(s) for two finished typed writes`);
  }
  step("the client's write reads \"gate-laptop\" and its command; both typed rows offer a jump");

  // **ONE ACTOR'S LINE IS NOT THE NEXT ACTOR'S.** The client's row is stamped into the same 2 s
  // burst as the console's typed line (see the burst's instant above); time alone would join them
  // into one line. The card must show the newest actor's own command, and the rail must still draw
  // the two commands as two rows.
  try {
    await page.waitForFunction(
      () => document.querySelector('.session-card-input')?.textContent === 'npm test -- --run',
      undefined,
      { timeout: waitBudget(5_000) }
    );
  } catch {
    const shown = await page
      .locator('.session-card-input')
      .textContent()
      .catch(() => null);
    throw new Error(
      `the session card showed ${JSON.stringify(shown)} after the client's write; ` +
        `it joined two actors' lines`
    );
  }
  const commandTitles = await page.evaluate(() =>
    [...document.querySelectorAll('.activity-rail .activity-card-title')].map(
      (node) => node.textContent
    )
  );
  const markerCards = commandTitles.filter((title) => title === MARKER).length;
  const clientCards = commandTitles.filter((title) => title === 'npm test -- --run').length;
  if (markerCards !== 1 || clientCards !== 1) {
    throw new Error(
      `the rail drew ${markerCards} marker card(s) and ${clientCards} client card(s) for two commands`
    );
  }
  step(
    "the client's line stays its own: the card shows only its command and the rail keeps two command cards"
  );

  const terminalRailBranches = new Set();
  for (const width of [1440, 1920]) {
    await page.setViewportSize({ width, height: 960 });
    await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    const layout = await page.evaluate(() => {
      const pane = document.querySelector('.terminal-main-pane');
      const box = (element) => {
        if (!element) return null;
        const { x, y, width, height } = element.getBoundingClientRect();
        return { x, y, width, height };
      };
      if (!pane) return null;
      const style = getComputedStyle(pane);
      const stage = pane.querySelector('.terminal-stage');
      return {
        contentWidth: pane.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight),
        cutoff: 48 * parseFloat(getComputedStyle(document.documentElement).fontSize),
        columns: stage ? getComputedStyle(stage).gridTemplateColumns : null,
        stage: box(stage),
        output: box(pane.querySelector('.terminal-screens')),
        rail: box(pane.querySelector('.terminal-context > .activity-rail'))
      };
    });
    if (!layout || !Number.isFinite(layout.contentWidth) || !Number.isFinite(layout.cutoff) || layout.cutoff <= 0 ||
        [layout.stage, layout.output, layout.rail].some((box) => !box || box.width <= 0 || box.height <= 0)) {
      throw new Error(`at ${width} the terminal has no complete container geometry: ${JSON.stringify(layout)}`);
    }
    const { stage, output, rail: activity } = layout;
    const beside = layout.contentWidth >= layout.cutoff;
    const inside = [output, activity].every((box) => box.x >= stage.x - 1 && box.x + box.width <= stage.x + stage.width + 1);
    const placed = beside
      ? activity.x >= output.x + output.width - 1 && Math.abs(activity.y - output.y) <= 1
      : activity.y >= output.y + output.height - 1 && Math.abs(activity.x - output.x) <= 1 && Math.abs(activity.width - output.width) <= 1;
    if (!inside || !placed || beside !== (width === 1920)) {
      throw new Error(`at ${width} the terminal rail violates its independent 48rem container layout: ${JSON.stringify(layout)}`);
    }
    terminalRailBranches.add(beside ? 'beside' : 'stacked');
    await page.screenshot({ path: path.join(OUT, `03b-activity-rail-${width}.png`) });
    step(`at ${width} the activity rail is ${beside ? 'beside' : 'below'} the terminal: ${JSON.stringify(layout)}`);
  }
  if (terminalRailBranches.size !== 2) throw new Error('The terminal rail did not exercise both container layout branches');

  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(500));
  const stage390 = await page.locator('.terminal-screens').boundingBox();
  const rail390 = await rail.boundingBox();
  if (!stage390 || !rail390 || rail390.y < stage390.y + stage390.height - 1) {
    throw new Error(
      `at 390 the rail is ${JSON.stringify(rail390)} and the screen column ${JSON.stringify(stage390)}`
    );
  }
  const overflow390 = await page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth
  );
  if (overflow390 > 0) {
    throw new Error(`the terminal page with its rail scrolls sideways at 390 by ${overflow390} px`);
  }
  const retention390 = page.locator('.activity-rail-foot details.activity-rail-retention');
  const retentionSummary390 = retention390.locator(':scope > summary');
  const footerState390 = await page.evaluate(() => {
    const retention = document.querySelector('.activity-rail-foot details.activity-rail-retention');
    const stage = document.querySelector('.terminal-stage');
    const layout = document.querySelector('.terminal-layout');
    if (!(retention instanceof HTMLDetailsElement) || !retention.querySelector(':scope > summary') ||
        !stage || !layout) return null;
    return { open: retention.open, stageTop: stage.scrollTop, stageLeft: stage.scrollLeft,
      layoutTop: layout.scrollTop, layoutLeft: layout.scrollLeft };
  });
  if (!footerState390) throw new Error('at 390 the footer has no native disclosure or scroll owners');
  try {
    if (!footerState390.open) await retentionSummary390.click();
    if (!(await retention390.evaluate((element) => element.open))) {
      throw new Error('at 390 the native footer summary did not open its disclosure');
    }
    // **THE FOOTER MUST BE REACHABLE, NOT JUST PRESENT.** The stage is the phone's scroll container
    // once the rail stacks inside it; a clipped footer would hide the window/history/dropped-lines
    // disclosures the rail exists to state. Open the native disclosure before measuring the full footer.
    const stageScroll = await page.evaluate(() => {
      const stage = document.querySelector('.terminal-stage');
      return stage ? { scrollHeight: stage.scrollHeight, clientHeight: stage.clientHeight } : null;
    });
    if (!stageScroll || stageScroll.scrollHeight <= stageScroll.clientHeight) {
      throw new Error(`the stacked terminal stage did not scroll: ${JSON.stringify(stageScroll)}`);
    }
    await page.evaluate(() => {
      const stage = document.querySelector('.terminal-stage');
      if (stage) stage.scrollTop = stage.scrollHeight;
    });
    await page.waitForTimeout(waitBudget(300));
    // A3's phone workspace has two real scroll owners. The stage scroll reaches its last row;
    // a native wheel over the layout's edge then brings that row through the outer viewport.
    const layout390 = await page.locator('.terminal-layout').boundingBox();
    if (!layout390 || layout390.width <= 0 || layout390.height <= 0) {
      throw new Error(`at 390 the terminal layout has no wheel target: ${JSON.stringify(layout390)}`);
    }
    await page.mouse.move(layout390.x + layout390.width - 4, layout390.y + 12);
    await page.mouse.wheel(0, 1200);
    await page.waitForFunction(() => {
      const layout = document.querySelector('.terminal-layout');
      const foot = document.querySelector('.activity-rail-foot')?.getBoundingClientRect();
      const panel = document.querySelector('.terminal-panel')?.getBoundingClientRect();
      return layout?.scrollTop > 0 && foot && panel && foot.bottom <= panel.bottom + 1;
    }, undefined, { timeout: waitBudget(3000) });
    const foot390 = await page.locator('.activity-rail-foot').boundingBox();
    const panel390 = await page.locator('.terminal-panel').boundingBox();
    if (!foot390 || !panel390 || foot390.y + foot390.height > panel390.y + panel390.height + 1) {
      throw new Error(
        `at 390 the rail footer is ${JSON.stringify(foot390)} inside the panel ${JSON.stringify(panel390)}`
      );
    }
    const footerClip390 = await page.evaluate(() => {
      const footer = document.querySelector('.activity-rail-foot');
      const rect = footer.getBoundingClientRect();
      const clip = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
      const ancestors = [];
      for (let element = footer.parentElement; element; element = element.parentElement) {
        const bounds = element.getBoundingClientRect();
        const style = getComputedStyle(element);
        ancestors.push({
          tag: element.tagName, className: element.className, scrollTop: element.scrollTop,
          scrollHeight: element.scrollHeight, clientHeight: element.clientHeight,
          overflowX: style.overflowX, overflowY: style.overflowY
        });
        if (['auto', 'scroll', 'hidden', 'clip'].includes(style.overflowX)) {
          clip.left = Math.max(clip.left, bounds.left + parseFloat(style.borderLeftWidth));
          clip.right = Math.min(clip.right, bounds.right - parseFloat(style.borderRightWidth));
        }
        if (['auto', 'scroll', 'hidden', 'clip'].includes(style.overflowY)) {
          clip.top = Math.max(clip.top, bounds.top + parseFloat(style.borderTopWidth));
          clip.bottom = Math.min(clip.bottom, bounds.bottom - parseFloat(style.borderBottomWidth));
        }
      }
      return {
        visible: rect.width > 0 && rect.height > 0 && rect.left >= clip.left - 1 &&
          rect.right <= clip.right + 1 && rect.top >= clip.top - 1 && rect.bottom <= clip.bottom + 1,
        clip, ancestors
      };
    });
    if (!footerClip390.visible) {
      throw new Error(`at 390 the rail footer is clipped after real scrolling: ${JSON.stringify({ foot390, ...footerClip390 })}`);
    }
    const footText = (await page.locator('.activity-rail-foot').innerText()).trim();
    if (!/200-line machine-wide window/.test(footText)) {
      throw new Error(`the rail footer lost its window disclosure at 390: "${footText}"`);
    }
    if (!/keeps no\s+per-session history/.test(footText) ||
        !/dropped line is never invented/.test(footText)) {
      throw new Error(`the opened rail footer lost its history/dropped-line disclosure at 390: "${footText}"`);
    }
    await page.screenshot({ path: path.join(OUT, '03c-activity-rail-390.png') });
    step(
      'at 390 the rail stacks under the screen at full width with no horizontal overflow, and its ' +
        'disclosures scroll into view'
    );
  } finally {
    if ((await retention390.evaluate((element) => element.open)) !== footerState390.open) {
      await retentionSummary390.click();
    }
    if ((await retention390.evaluate((element) => element.open)) !== footerState390.open) {
      throw new Error('at 390 the native footer disclosure did not restore its original state');
    }
    await page.evaluate((original) => {
      const stage = document.querySelector('.terminal-stage');
      const layout = document.querySelector('.terminal-layout');
      stage.scrollTop = original.stageTop;
      stage.scrollLeft = original.stageLeft;
      layout.scrollTop = original.layoutTop;
      layout.scrollLeft = original.layoutLeft;
    }, footerState390);
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(200));

  await page.screenshot({ path: path.join(OUT, '03-terminal-marker.png') });

  // **A CURSOR TOO OLD PAGES IN A REAL BROWSER.** The gate's stream for the second pty refuses its
  // first connection, and its MCP stub answers the page's limited reads with the retained output.
  // The page must draw that page, then open the stream at the cursor the page reached — not at the
  // refused cursor, and not at the retained start with a whole-ring subscribe frame.
  await page.getByRole('button', { name: 'New session' }).click();
  await page.locator('.term-host:not([hidden]) .xterm').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  await page.waitForFunction(
    (text) => {
      const rows = document.querySelector('.term-host:not([hidden]) .xterm-rows');
      return rows?.textContent?.includes(text) ?? false;
    },
    RETAINED_TEXT.trim(),
    { timeout: waitBudget(10_000) }
  );
  if (state.oldCursorRefusals < 1) {
    throw new Error('the stream never refused a cursor as older than the retained output');
  }
  if (state.limitedReads < 1) {
    throw new Error('the page never paged the retained output with terminal.read limit');
  }
  if (state.limitedFrom !== RETAINED_FROM) {
    throw new Error(`the page paged from ${state.limitedFrom}, not the retained start ${RETAINED_FROM}`);
  }
  if (state.limitedReads !== 1) {
    throw new Error(
      `the page made ${state.limitedReads} limited reads; one short page is the ring's end`
    );
  }
  // **THE RESUMED CONNECTION IS ASYNCHRONOUS; THIS SAMPLE WAS NOT.** The xterm row above proves the
  // page drew the retained bytes, but the stream that follows is an `EventSource`: the page calls
  // `connect()` at the cursor it reached and the browser opens that connection on its own tick.
  // Sampling `retainedFrom` once read `null` while the connection was still in flight ("the page
  // resumed the stream at null, not the reached cursor 1050", 2026-12-06), which is a race in this
  // leg rather than a page that resumed wrongly. Wait for the page's own resumed connection, then
  // assert its exact cursor: a page that resumes at the wrong cursor still fails below, and a page
  // that never resumes fails with the message it had. The bound is the same 10 s every other wait
  // in this gate uses; nothing about the assertion is loosened.
  const resumedBy = Date.now() + 10_000;
  while (state.retainedFrom === null && Date.now() < resumedBy) {
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  if (state.retainedFrom !== RETAINED_END) {
    throw new Error(
      `the page resumed the stream at ${state.retainedFrom}, not the reached cursor ${RETAINED_END}`
    );
  }
  if (await page.locator('.terminal-fault').count()) {
    throw new Error('the too-old refusal left its sentence on the tab after the retained bytes arrived');
  }
  step('a cursor too old paged the ring, drew it and resumed the stream at the reached cursor');
  await page.screenshot({ path: path.join(OUT, '04-terminal-retained.png') });

  // **THE TRAY'S DEEP LINKS ARE VIEW ONLY, AND ONE-SHOT.** The shell cannot address this page's
  // dialog or its address field, so it names a request in the fragment and the page consumes it:
  // the Connect dialog opens with the requested kind, the Browser view opens with the address
  // prefilled, and neither is a device call — no `terminal.create`, no `browser.open`. The writer
  // then canonicalises the fragment (proving a repeated click has a new hash to arrive on).
  const createdBeforeLink = state.created;
  await page.goto(base + '/#device/terminal/new=ssh', { waitUntil: 'domcontentloaded' });
  await page.getByRole('dialog', { name: 'New terminal session' }).waitFor({ timeout: waitBudget(10_000) });
  const linkedKind = await page.locator('#connect-kind').inputValue();
  if (linkedKind !== 'ssh') {
    throw new Error(`the terminal deep link opened the dialog with kind ${JSON.stringify(linkedKind)}`);
  }
  if (state.created !== createdBeforeLink) {
    throw new Error('the terminal deep link created a session; it may only open the dialog');
  }
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/terminal', null, {
    timeout: waitBudget(10_000)
  });
  // The dialog's entrance and the tab strip's segment wash are transitions, and the screenshot is
  // the evidence: let them settle rather than photographing half a highlight.
  await page.waitForTimeout(waitBudget(250));
  await page.screenshot({ path: path.join(OUT, 'round11-terminal-new-ssh.png') });
  await page.keyboard.press('Escape');
  await page
    .getByRole('dialog', { name: 'New terminal session' })
    .waitFor({ state: 'detached', timeout: waitBudget(10_000) });
  step(
    'a terminal deep link opened the connect dialog with kind ssh, created no session, and ' +
      'the writer canonicalised the fragment to #device/terminal'
  );

  const browserOpensBeforeLink = state.browserOpens;
  await page.goto(base + '/#device/browser/open=https%3A%2F%2Fexample.test%2Fa', {
    waitUntil: 'domcontentloaded'
  });
  await page.getByRole('textbox', { name: 'Address', exact: true }).waitFor({ timeout: waitBudget(10_000) });
  const linkedBrowser = await page.evaluate(() => ({
    hash: window.location.hash,
    view:
      [...document.querySelectorAll('.screen-view-head button')]
        .find((button) => button.getAttribute('aria-pressed') === 'true')
        ?.textContent?.trim() ?? '',
    address: document.querySelector('input[aria-label="Address"]')?.value ?? null
  }));
  if (linkedBrowser.view !== 'Browser') {
    throw new Error(`the browser deep link did not select the Browser view: ${JSON.stringify(linkedBrowser)}`);
  }
  if (linkedBrowser.address !== 'https://example.test/a') {
    throw new Error(`the browser deep link prefilled ${JSON.stringify(linkedBrowser.address)}`);
  }
  if (state.browserOpens !== browserOpensBeforeLink) {
    throw new Error('the browser deep link called browser.open; it may only prefill the address');
  }
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/screen/browser', null, {
    timeout: waitBudget(10_000)
  });
  // The tab strip's segment wash and the Screen view's segment are transitions; settle before the
  // evidence is taken so neither is photographed mid-highlight.
  await page.waitForTimeout(waitBudget(250));
  await page.screenshot({ path: path.join(OUT, 'round11-browser-open.png') });
  step(
    'a browser deep link selected Screen → Browser and prefilled https://example.test/a, ' +
      'opened nothing, and the writer canonicalised the fragment to #device/screen/browser'
  );
  // The page keeps the Screen view in state across fragment changes; the later Screen legs measure
  // the desktop view, so this leg gives it back before moving on.
  await page.getByRole('button', { name: 'Machine screen' }).click();
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/screen', null, {
    timeout: waitBudget(10_000)
  });

  await page.getByRole('button', { name: 'Activity' }).click();
  await page.getByRole('heading', { name: 'Activity' }).waitFor({ timeout: waitBudget(10_000) });

  // THE DAY'S SENTENCE, AND ONE CONTROL TO SEE THE AI ALONE. Activity is the audit: every caller is
  // drawn by default — all 77 rows — and the hub's console-reads chip must not appear here. Its own
  // "Clients only" control is the way to narrow. The sentence is the day's and keeps its one
  // `client calls` noun; the control's count names its own fetched window.
  const expectedCount = `Today (00:00–now): ${TODAY_CLIENT} client ${
    TODAY_CLIENT === 1 ? 'call' : 'calls'
  }.`;
  const countText = (await page.locator('.activity-today').textContent())?.trim();
  if (countText !== expectedCount) {
    throw new Error(`the Activity header stated "${countText}", expected "${expectedCount}"`);
  }
  if ((countText.match(/client calls?/g) ?? []).length !== 1) {
    throw new Error(`the Activity header did not keep one client-calls noun: "${countText}"`);
  }
  const filterLabels = await page.evaluate(() => ({
    machines: document.querySelector('#timeline-machines-label')?.textContent?.trim() ?? '',
    callers: document.querySelector('#timeline-callers-label')?.textContent?.trim() ?? '',
    chipText: document.querySelector('.timeline-callers button')?.textContent?.trim() ?? ''
  }));
  // **ONE LEFT EDGE PER SUBJECT, ONE BASELINE PER ROW (the thirty-fourth list, item 2).** Measured at
  // 1440 before the grid: `MACHINES` x=314, `CALLERS` x=919, the count sentence x=1001 and
  // `Search activity` x=1070 on three baselines (241, 267, 323). The bar is one grid now; this leg
  // reads the edges and fails when a subject is off its own column.
  const filterGrid = await page.evaluate(() => {
    const box = (element) => {
      if (!element) return null;
      const rect = element.getBoundingClientRect();
      return {
        x: Math.round(rect.x),
        y: Math.round(rect.y),
        w: Math.round(rect.width),
        h: Math.round(rect.height)
      };
    };
    const byId = (id) => box(document.getElementById(id));
    const search = document.querySelector('.timeline-search');
    return {
      machinesLabel: byId('timeline-machines-label'),
      machinesChips: box(document.querySelector('.timeline-machines')),
      callersLabel: byId('timeline-callers-label'),
      callersChips: box(document.querySelector('.timeline-callers')),
      count: byId('timeline-clients-window'),
      bar: box(document.querySelector('.timeline-filters')),
      searchLabel: search ? box(search.querySelector('span')) : null,
      searchField: search ? box(search.querySelector('input')) : null
    };
  });
  // **NOTHING IN THE BAR MAY BE WIDER THAN THE BAR.** A fixed third column overflowed it by 143 px
  // on the live page (the search's right edge at 1501 against a bar ending at 1358), which the
  // label-alignment checks above could not see: every label was still on its own column.
  const barRight = await page.evaluate(() => {
    const bar = document.querySelector('.timeline-filters');
    const search = document.querySelector('.timeline-search');
    if (!bar || !search) return null;
    return {
      bar: Math.round(bar.getBoundingClientRect().right),
      search: Math.round(search.getBoundingClientRect().right),
      field: Math.round(search.querySelector('input')?.getBoundingClientRect().right ?? 0)
    };
  });
  if (barRight && (barRight.search > barRight.bar + 1 || barRight.field > barRight.bar + 1)) {
    throw new Error(`the filter bar overflows itself: ${JSON.stringify(barRight)}`);
  }
  const off = (a, b, what) => {
    if (a === null || b === null) return `${what}: missing`;
    return Math.abs(a.x - b.x) > 1 ? `${what}: ${a.x} vs ${b.x}` : null;
  };
  const misaligned = [
    off(filterGrid.machinesLabel, filterGrid.machinesChips, 'Machines label/chips'),
    off(filterGrid.callersLabel, filterGrid.callersChips, 'Callers label/chips'),
    off(filterGrid.searchLabel, filterGrid.searchField, 'Search label/field')
  ].filter(Boolean);
  if (misaligned.length !== 0) {
    throw new Error(`the Activity filter bar has edges off its columns: ${misaligned.join('; ')}`);
  }
  // **THE COUNT IS NOT A COLUMN ANY MORE (the ninety-fourth list).** This step used to require the count to
  // start on the Callers column's own x — it was a third item inside that block, and it wrapped to two lines
  // there, making the block 91 px while the machines block beside it was 49 and pushing the record's first
  // row to 455 of a 900 px viewport. The count is a sentence about the READ; it now has its own line under
  // the controls. What this step still holds is that it is nowhere inside the filter row at all.
  if (filterGrid.count && filterGrid.bar) {
    // **IT THROWS WHEN THE COUNT IS INSIDE THE ROW, NOT WHEN IT IS OUTSIDE IT** — the first draft of this
    // step had the comparison inverted and failed on the very page it was meant to bless (measured y 373
    // against a row ending at 357). A gate whose failure message contradicts its condition is a gate nobody
    // has read.
    if (filterGrid.count.y >= filterGrid.bar.y && filterGrid.count.y <= filterGrid.bar.y + filterGrid.bar.h) {
      throw new Error(
        `the caller count is back inside the filter row (count y ${filterGrid.count.y}, row ${filterGrid.bar.y}+${filterGrid.bar.h})`
      );
    }
  }
  // **THE MACHINE CHIPS STAY ON ONE LINE WHEN THE BAR CAN HOLD THEM (1440).** The first grid gave
  // that column the leftover `1fr` (444 px) and the five chips — 581 px of text — wrapped, growing
  // the bar instead of tightening it. At the gate's own 1280 width they legitimately take a second
  // line, which is what a wrapping chip row is for; the width is recorded with the measurement so
  // the number is not read as a contract the page never made.
  if (filterGrid.machinesChips) {
    const width = await page.evaluate(() => window.innerWidth);
    if (width >= 1400 && filterGrid.machinesChips.h > 34) {
      throw new Error(
        `the machine chips wrap onto a second row at ${width} px (${filterGrid.machinesChips.h} px tall)`
      );
    }
  }
  // **THE TWO SUBJECTS BESIDE EACH OTHER SHARE A BASELINE; THE SEARCH IS ITS OWN ROW.** The bar is a
  // flex row of blocks, so the machine and caller labels must agree and the right-aligned search may
  // sit lower — what may not happen is a label drifting off its own content.
  const pairs = [filterGrid.machinesLabel, filterGrid.callersLabel].filter(Boolean).map((l) => l.y);
  if (pairs.length > 1 && Math.abs(pairs[0] - pairs[1]) > 1) {
    throw new Error(`the filter bar's machine and caller labels sit on ${pairs.join(' / ')}`);
  }
  step(
    `the Activity filter bar aligns each subject with its own column: labels on y=${pairs[0]}, ` +
      `count at x=${filterGrid.count?.x} under the callers, search field at x=${filterGrid.searchField?.x}`
  );

  if (filterLabels.machines !== 'Machines' || filterLabels.callers !== 'Callers') {
    throw new Error(
      `the Activity filters are not labelled: ${JSON.stringify(filterLabels)}`
    );
  }
  // The chip's own word is `Clients only`; the count beside it now names what it counted
  // (`client calls` while the chip is off), which is the point of the sentence below.
  if (filterLabels.chipText !== 'Clients only') {
    throw new Error(
      `the caller control's own label read "${filterLabels.chipText}", not "Clients only"`
    );
  }

  // **EVERY TEXT NODE ON THE PAGE MEETS AA ON THE SURFACE IT ACTUALLY SITS ON (the twenty-ninth
  // list, the contrast read).** The Rust gate measures token pairs; it cannot see WHICH token a
  // component picked, and the chip picked the wrong one — `--ink-muted` on `--panel-3` was 4.40:1,
  // five chips on this page, while the same grey passed on the page and on a card. This leg measures
  // every leaf text node on Activity at 1440 against its nearest opaque ancestor's background.
  // The chip that regressed lives in the machine filter and the caller filter, and this is where
  // those are drawn (`#timeline-machines-label` was just read above), so the scan runs here.
  const aaScan = await page.evaluate(() => {
    const parse = (colour) => {
      const match = colour.match(/rgba?\(([^)]+)\)/);
      if (!match) return null;
      const parts = match[1].split(',').map((value) => parseFloat(value));
      return { r: parts[0], g: parts[1], b: parts[2], a: parts.length > 3 ? parts[3] : 1 };
    };
    const luminance = (colour) => {
      const channel = (value) => {
        const v = value / 255;
        return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
      };
      return 0.2126 * channel(colour.r) + 0.7152 * channel(colour.g) + 0.0722 * channel(colour.b);
    };
    const ratio = (a, b) => {
      const one = luminance(a);
      const two = luminance(b);
      return (Math.max(one, two) + 0.05) / (Math.min(one, two) + 0.05);
    };
    const surfaceOf = (element) => {
      let node = element;
      while (node && node !== document.documentElement) {
        const style = getComputedStyle(node);
        const background = parse(style.backgroundColor);
        if (background && background.a > 0.9) return background;
        node = node.parentElement;
      }
      return { r: 255, g: 255, b: 255, a: 1 };
    };
    const nodes = [...document.querySelectorAll('main *')].filter((element) => {
      if (element.children.length) return false;
      if (!(element.textContent ?? '').trim()) return false;
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.height > 0;
    });
    const fails = [];
    for (const element of nodes) {
      const style = getComputedStyle(element);
      // A disabled or aria-hidden node is not text a reader is asked to read.
      if (element.closest('[aria-hidden="true"]')) continue;
      const ink = parse(style.color);
      const wash = surfaceOf(element);
      if (!ink || !wash) continue;
      const size = parseFloat(style.fontSize);
      const bold = parseInt(style.fontWeight, 10) >= 700;
      const needs = size >= 18.66 || (size >= 14 && bold) ? 3 : 4.5;
      const measured = ratio(ink, wash);
      if (measured < needs) {
        fails.push({
          text: (element.textContent ?? '').trim().slice(0, 30),
          size: Math.round(size),
          colour: style.color,
          wash: `rgb(${Math.round(wash.r)},${Math.round(wash.g)},${Math.round(wash.b)})`,
          measured: Math.round(measured * 10) / 10,
          needs
        });
      }
    }
    return { measured: nodes.length, fails: fails.slice(0, 6), total: fails.length };
  });
  if (aaScan.total !== 0) {
    throw new Error(`text on Activity fails AA: ${JSON.stringify(aaScan)}`);
  }
  step(
    `every text node on Activity meets AA on the surface it sits on (${aaScan.measured} nodes measured)`
  );

  const filterCount = page.locator('#timeline-clients-window');
  // The count's first render can be the live rows alone: the fetched window arrives on its own
  // read, and a one-line window has no span to state. Wait for the whole record so this assertion
  // measures the window the page ends with, not the empty list it started from.
  // **THE SPAN IS WITHHELD WHEN THE LIST IS NARROWED (the thirty-seventh list).** A previous leg
  // selects a machine (or types a search), and the count then names the set it counted instead of
  // joining a filtered number to the unfiltered window's span. So the wait is for a NUMBER, not for
  // 'spanning': the count is ready when it states one, and the span is asserted below only when the
  // bar is unfiltered.
  await page.waitForFunction(
    () =>
      /\d+ (client call|client calls|row|rows)/.test(
        document.querySelector('#timeline-clients-window')?.textContent ?? ''
      ),
    undefined,
    { timeout: waitBudget(10_000) }
  );
  const filterCountText = (await filterCount.textContent())?.trim() ?? '';
  // **THE COUNT SAYS WHICH NOUN IT COUNTED.** The measured timeline put `353 rows in this window`
  // over a list drawing 891 rows: the number is the client-call subset, not the window's size. The
  // span's exact value depends on live rows this run adds, so the gate proves the noun and the
  // duration; the unit suite pins the arithmetic.
  // **THE SENTENCE STATES ONE SET (the thirty-seventh list).** A previous leg selects a machine, so
  // this count is narrowed: it names the machine it counted and it withholds the span, because the
  // span belongs to the whole read. Both forms are accepted here — the unfiltered one keeps its
  // span, the narrowed one names its scope — and what is refused is a number joined to a span that
  // describes a different set.
  const allClientNoun = ALL_CLIENT === 1 ? 'client call' : 'client calls';
  const countForms = [
    // **THE WINDOW NAMES WHERE IT STARTS (the forty-third list).** A length alone cannot reconcile
    // this count with the day's above it: measured live, a 12 h 15 m window read at 19:48 starts at
    // 07:33 and the day's count covers midnight onward, so 629 > 206 was true and looked false.
    new RegExp(
      `^${ALL_CLIENT} ${allClientNoun} in the loaded window · from \\d+(:| )\\d+( (AM|PM))?` +
        `, spanning \\d+(s|m|h)( \\d+(s|m))?$`
    ),
    new RegExp(`^${ALL_CLIENT} ${allClientNoun} on \\S+ in the loaded window$`),
    // A live run may narrow by MACHINE while the count is still the whole window's; both are one set.
    new RegExp(`^${ALL_CLIENT} ${allClientNoun} (on \\S+ )?matching the search in the loaded window$`)
  ];
  if (!countForms.some((form) => form.test(filterCountText))) {
    throw new Error(
      `the Clients only control stated "${filterCountText}", expected its count and its OWN set ` +
        `(either "… in the loaded window · spanning <span>" or "… on <machine> in the loaded window")`
    );
  }
  // THE SOURCE LINE, ONCE, BESIDE THE WINDOW SENTENCE. It says what is read, not what is drawn:
  // the file's size must be the server's, and a rotation the page was told about must be stated.
  const sourceLine = page.locator('.audit-source');
  await sourceLine.waitFor({ timeout: waitBudget(10_000) });
  const sourceText = (await sourceLine.textContent())?.trim() ?? '';
  if (!sourceText.startsWith('Reading audit.jsonl — 8.4 MiB, lines since ')) {
    throw new Error(`the source line did not state the file and its size: "${sourceText}"`);
  }
  if (!sourceText.includes('rotated once, older lines start ')) {
    throw new Error(`the source line did not state the rotation: "${sourceText}"`);
  }
  step(`the window states the file it reads: ${sourceText}`);
  // **A DAY IS SIXTY ROWS AND ONE DOOR (backlog item 2).** The fixture is one day of 79 rows, so the
  // page draws the newest 60 and the door states the rest; pressing it draws the whole day.
  // **THE DAY'S RECORD IS A LIST, NOT A STACK OF 118 BOXES (the twenty-seventh list, item 2).**
  // Measured before this leg existed: Activity's Timeline at 1440 drew 150 bordered elements for
  // 8,270 characters, 118 of them `.timeline-row` border-tops and 25 `.timeline-caller` pills, so
  // every call was boxed off from the one above it. The rows are lines of one list now, and the
  // caller is a small-caps word rather than a pill — this leg fails if either comes back.
  const timelineBorders = await page.evaluate(() => {
    const main = document.querySelector('main');
    let bordered = 0;
    const byClass = {};
    for (const element of main.querySelectorAll('*')) {
      const style = getComputedStyle(element);
      const any = ['Top', 'Right', 'Bottom', 'Left'].some(
        (side) =>
          (parseFloat(style[`border${side}Width`]) || 0) > 0 &&
          style[`border${side}Style`] !== 'none'
      );
      if (!any) continue;
      bordered += 1;
      const key =
        typeof element.className === 'string' && element.className
          ? element.className.split(' ')[0]
          : element.tagName.toLowerCase();
      byClass[key] = (byClass[key] ?? 0) + 1;
    }
    return {
      bordered,
      chars: (main.innerText ?? '').length,
      rowRules: byClass['timeline-row'] ?? 0,
      callerPills: [...document.querySelectorAll('.timeline-caller')].filter((element) => {
        const style = getComputedStyle(element);
        return ['Top', 'Right', 'Bottom', 'Left'].some(
          (side) =>
            (parseFloat(style[`border${side}Width`]) || 0) > 0 &&
            style[`border${side}Style`] !== 'none'
        );
      }).length
    };
  });
  if (timelineBorders.rowRules !== 0) {
    throw new Error(
      `the timeline draws ${timelineBorders.rowRules} rules between its rows; the day is one list`
    );
  }
  if (timelineBorders.callerPills !== 0) {
    throw new Error(
      `the timeline draws ${timelineBorders.callerPills} caller pills; the caller is a word`
    );
  }
  step(
    `the timeline is one list: ${timelineBorders.bordered} bordered elements for ` +
      `${timelineBorders.chars} chars, no row rules, no caller pills`
  );

  const drawnRows = await page.locator('.timeline-row').count();
  const dayDoors = page.locator('.timeline-more');
  if ((await dayDoors.count()) !== 1) {
    throw new Error(`Activity drew ${await dayDoors.count()} day doors for one long day`);
  }
  const doorText = (await dayDoors.textContent())?.trim() ?? '';
  if (!/^Show the rest of today \(\d+ more\)/.test(doorText)) {
    throw new Error(`the day door read ${JSON.stringify(doorText)}`);
  }
  if (drawnRows !== 60) {
    throw new Error(`Activity drew ${drawnRows} rows before the fold, not the day's 60`);
  }
  await dayDoors.click();
  if (await page.locator('.timeline-more').count()) {
    throw new Error('the day door stayed after the day was opened');
  }
  const allActivityRows = await page.locator('.timeline-row').count();
  // **THE PAGE'S OWN WRITES ARE AUDIT ROWS.** The console records every call, so the two
  // `terminal.write` lines the session-card leg typed are drawn beside the fetched window. The
  // fixture is that window; the live rows this run added are the difference.
  // The marker's two console writes plus the rail's one client frame: three live rows on top of
  // the fixture, and the last of them is the only client one.
  const expectedActivityRows = FIXTURE_LINES.length + state.writeCalls + 1;
  if (allActivityRows !== expectedActivityRows) {
    throw new Error(
      `Activity drew ${allActivityRows} rows; the audit's default is all ${expectedActivityRows}`
    );
  }
  if ((await page.locator('.timeline-console-reads').count()) !== 0) {
    throw new Error('Activity drew the hub\'s console-reads chip');
  }
  const clientsChip = page.getByRole('button', { name: 'Clients only' });
  if ((await clientsChip.getAttribute('aria-pressed')) !== 'false') {
    throw new Error('the Clients only control was pressed before it was chosen');
  }
  if ((await clientsChip.getAttribute('aria-describedby')) !== 'timeline-clients-window') {
    throw new Error('the Clients only control does not point at its window count');
  }
  await clientsChip.click();
  await page.waitForFunction(
    (expected) => document.querySelectorAll('.timeline-row').length === expected,
    ALL_CLIENT,
    { timeout: waitBudget(10_000) }
  );
  if ((await clientsChip.getAttribute('aria-pressed')) !== 'true') {
    throw new Error('the Clients only chip did not report its pressed state');
  }
  // THE HEADER DOES NOT FOLLOW THE CONTROL. It is the day's sentence; the control's own count is
  // the fetched window's subset, labelled as such. A second `client calls` number here is the
  // nineteenth item's defect, so the sentence must be unchanged while the rows narrow.
  const narrowedCount = (await page.locator('.activity-today').textContent())?.trim();
  if (narrowedCount !== expectedCount) {
    throw new Error(
      `the Clients only control changed the day's sentence to "${narrowedCount}"`
    );
  }
  const narrowedCountLabel = (await filterCount.textContent())?.trim() ?? '';
  // Pressed, the subset is the list, so the same number and window are named `rows`. **AND THE SET IS
  // STILL THE ONE IT NAMES (the thirty-seventh list):** this leg runs with a machine selected, so the
  // sentence names that machine and withholds the whole read's span.
  const pressedForms = [
    new RegExp(
      `^${ALL_CLIENT} rows in the loaded window · from \\d+(:| )\\d+( (AM|PM))?` +
        `, spanning \\d+(s|m|h)( \\d+(s|m))?$`
    ),
    new RegExp(`^${ALL_CLIENT} rows on \\S+ in the loaded window$`)
  ];
  if (!pressedForms.some((form) => form.test(narrowedCountLabel))) {
    throw new Error(
      `the Clients only control lost its window count while pressed: "${narrowedCountLabel}"`
    );
  }
  const narrowed = (await page.locator('.timeline-row').first().textContent()) ?? '';
  // The rail's live client frame is newer than every fixture client call, so it is the first row
  // this narrowed list draws; the chip must keep it, not the fixture's older run.
  if (!narrowed.includes(LIVE_CLIENT_TEXT)) {
    throw new Error(`the Clients only chip kept a row that is not the client's call: "${narrowed}"`);
  }
  await clientsChip.click();
  await page.waitForFunction(
    (expected) => document.querySelectorAll('.timeline-row').length === expected,
    allActivityRows,
    { timeout: waitBudget(10_000) }
  );
  // THE RECORD'S SHAPE, MEASURED. The day is a heading, the verb is the scale's 14 px, the machine
  // and age are on a second line, and the technical hints are the footer after the timeline. The
  // page is not Home's card: no installer, no verdict block. The sizes are the seven-step scale's
  // tokens (`--fs-lg` 17, `--fs-xl` 22, `--fs-md` 14), not raw pixels (312da21).
  const activityDesign = await page.evaluate(() => {
    const sentence = document.querySelector('.activity-today');
    const day = document.querySelector('.timeline-day-label');
    const verb = document.querySelector('.timeline-sentence');
    const row = document.querySelector('.timeline-row');
    const timeline = document.querySelector('.timeline');
    const footer = document.querySelector('.timeline-footer');
    const facts = document.querySelector('.timeline-facts');
    const age = document.querySelector('.timeline-age');
    const machine = document.querySelector('.timeline-machine');
    const clock = document.querySelector('.timeline-row .timeline-time');
    const box = (el) => (el ? el.getBoundingClientRect() : null);
    const size = (el) => (el ? parseFloat(getComputedStyle(el).fontSize) : 0);
    return {
      sentence: size(sentence),
      day: size(day),
      verb: size(verb),
      rowHeight: box(row)?.height ?? 0,
      clockText: clock?.textContent?.trim() ?? '',
      clockTitle: clock?.getAttribute('title') ?? '',
      clockDateTime: clock?.getAttribute('datetime') ?? '',
      ageSize: size(age),
      ageDisplay: age ? getComputedStyle(age).display : '',
      machineAgeOnSecondLine:
        Boolean(facts) &&
        Boolean(age) &&
        Boolean(machine) &&
        (box(age)?.top ?? 0) > (box(verb)?.top ?? 0),
      footerAfterTimeline:
        Boolean(timeline) &&
        Boolean(footer) &&
        Boolean(timeline.compareDocumentPosition(footer) & Node.DOCUMENT_POSITION_FOLLOWING),
      footerText: footer?.textContent?.trim() ?? '',
      installer: document.querySelectorAll('.installer').length,
      verdict: document.querySelectorAll('.attention, .home-verdict-line').length
    };
  });
  // **THE HEAD DRAWS THREE STEPS, AND THE COUNT IS THE MIDDLE ONE (the hundred-and-seventh list).** The
  // eighty-second list read the count at **22** and asserted **13** — the subtitle's step — which made the head
  // read `22 / 13 / 12`: a title, then two near-identical small lines a reader could not tell apart (the day's
  // count and the stream's status, one at 13/500 and one at 12/400). **`head.maxHeadsPerPage: 1` could not see
  // this because both wore `.page-sub`.**
  // The count is the page's FACT, not its context: it leaves the subtitle slot and takes the `section` rung the
  // contract records (17), giving this head `22 → 17 → 13`. The subtitle slot itself is one line, at 13/400 muted.
  if (activityDesign.sentence !== 18) {
    throw new Error(
      `the head's count line is ${activityDesign.sentence}px; the count is the A3 section's rung (18) and the`
    );
  }
  // **THE DAY IS A SECTION, NOT A SECOND TITLE (the forty-ninth list).** This leg asserted 22 — the
  // page TITLE's size — and the day drew exactly that, one weight lighter, so the record's day read as
  // a second title above its rows. The contract's `section.h2` is 17 / 600; 22 is now a BUG here, not
  // the target.
  if (activityDesign.day !== 18) {
    throw new Error(`the day heading is ${activityDesign.day}px, not the A3 section level's 18px`);
  }
  if (activityDesign.verb !== 14) {
    throw new Error(`the row's verb is ${activityDesign.verb}px, not the scale's 14px`);
  }
  if (activityDesign.rowHeight < 60) {
    throw new Error(`the row is ${activityDesign.rowHeight}px tall, not a record row`);
  }
  // The Timeline's clock is the same element as the Table's and the Runs history's: `HH:MM:SS`,
  // the UTC instant in `dateTime`, the exact local moment in the title (audit-43 F8).
  if (!/^\d{2}:\d{2}:\d{2}$/.test(activityDesign.clockText)) {
    throw new Error(`the Timeline's clock reads ${JSON.stringify(activityDesign.clockText)}`);
  }
  if (!/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} \(/.test(activityDesign.clockTitle)) {
    throw new Error(`the Timeline's clock title is ${JSON.stringify(activityDesign.clockTitle)}`);
  }
  if (!activityDesign.clockDateTime || Number.isNaN(Date.parse(activityDesign.clockDateTime))) {
    throw new Error(`the Timeline's clock carries ${JSON.stringify(activityDesign.clockDateTime)}`);
  }
  if (!activityDesign.machineAgeOnSecondLine) {
    throw new Error('the machine and age are not on the row\'s second line');
  }
  if (!activityDesign.footerAfterTimeline) {
    throw new Error('the window/source hints are not after the timeline');
  }
  if (!activityDesign.footerText.includes('Reading audit.jsonl')) {
    throw new Error(`the footer does not carry the source line: "${activityDesign.footerText}"`);
  }
  if (activityDesign.installer !== 0 || activityDesign.verdict !== 0) {
    throw new Error(
      `Activity drew Home's block: ${activityDesign.installer} installer(s), ${activityDesign.verdict} verdict(s)`
    );
  }
  step(
    `Activity's sentence is ${activityDesign.sentence}px, its day ${activityDesign.day}px, ` +
      `its verbs ${activityDesign.verb}px, its rows ${Math.round(activityDesign.rowHeight)}px; ` +
      `the hints are below the timeline and Home's block is absent`
  );

  // The phone keeps the record: no sideways scroll, the age still on the second line, the verb at
  // the same scale token (14 px).
  //
  // **THE PHONE'S FIRST SCREEN IS THE RECORD, NOT THE FILTERS (the hundred-and-thirty-fourth
  // list).** At phone width the filter fields fold behind the `Filters` button; a real phone mounts
  // folded. This page mounted at 1280, where the disclosure starts open, so merely resizing to 390
  // left that React state open and the filter panel (search, machines, callers) spent the phone's
  // first screen — the measured first row sat at y=1003 below the rail at y=783. Fold it through
  // the real button (the one disclosure both widths share) rather than reloading: the live rows
  // this run pushed over `/events` are page state, and a reload would drop them before the
  // rendered-acceptance leg clicks the client's row. Then assert the phone state — `Filters`
  // reports aria-expanded=false, the panel is absent, no retired-id chip is drawn — and measure
  // the record first.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(300));
  const filtersToggle390 = page.locator('.activity-filters-toggle');
  await filtersToggle390.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  if ((await filtersToggle390.getAttribute('aria-expanded')) === 'true') {
    await filtersToggle390.click();
  }
  if ((await filtersToggle390.getAttribute('aria-expanded')) !== 'false') {
    throw new Error('the 390 Filters button does not fold the filter fields');
  }
  await page
    .locator('.timeline-filters')
    .first()
    .waitFor({ state: 'detached', timeout: waitBudget(10_000) })
    .catch(() => {});
  if ((await page.locator('.timeline-filters').count()) !== 0) {
    throw new Error('the 390 Filters button reports collapsed but the filter panel is still drawn');
  }
  await waitForAnimationsSettled();
  const activity390 = await page.evaluate(() => {
    const recordViewport = document.querySelector('main#main')?.getBoundingClientRect() ?? null;
    const firstRow = document.querySelector('.timeline-row')?.getBoundingClientRect() ?? null;
    const clock = document.querySelector('.timeline-row .timeline-time');
    const seconds = document.querySelector('.timeline-row .timeline-clock-seconds');
    const secondsBox = seconds?.getBoundingClientRect();
    return {
      viewport: document.documentElement.clientWidth,
      scrollWidth: document.documentElement.scrollWidth,
      verb: parseFloat(getComputedStyle(document.querySelector('.timeline-sentence')).fontSize),
      clockText: clock?.textContent?.trim() ?? '',
      clockTitle: clock?.getAttribute('title') ?? '',
      secondsDisplay: seconds ? getComputedStyle(seconds).display : null,
      secondsWidth: Math.round(secondsBox?.width ?? 0),
      age: getComputedStyle(document.querySelector('.timeline-age')).display,
      oldChips: document.querySelectorAll('.timeline-machines .chip.is-old').length,
      machineChips: document.querySelectorAll('.timeline-machines .chip').length,
      firstRowTop: firstRow ? Math.round(firstRow.top) : null,
      visibleBottom: recordViewport ? Math.round(Math.min(recordViewport.bottom, innerHeight)) : null
    };
  });
  if (activity390.scrollWidth > activity390.viewport) {
    throw new Error(
      `Activity at 390 scrolls sideways: ${activity390.viewport}/${activity390.scrollWidth}`
    );
  }
  // **THE RETIRED IDS DO NOT SPEND THE PHONE'S FIRST SCREEN (audit-40 F5).** The two dated
  // `old id` chips are already options in the Table's Device filter; at 390 they took two full rows
  // above the record. With the filter fields folded they are not drawn at all, and the first record
  // must start above the bottom rail.
  if (activity390.oldChips !== 0) {
    throw new Error(`Activity kept ${activity390.oldChips} retired-id chip(s) at 390`);
  }
  if (activity390.firstRowTop === null || activity390.visibleBottom === null) {
    throw new Error('Activity at 390 drew no record or no rail to measure against');
  }
  if (activity390.firstRowTop >= activity390.visibleBottom) {
    throw new Error(
      `Activity's first record starts at y=${activity390.firstRowTop}, below the rail at ` +
        `y=${activity390.visibleBottom} — the filter chrome spent the first screen`
    );
  }
  if (activity390.verb !== 14) {
    throw new Error(
      `Activity at 390 dropped its verb to ${activity390.verb}px, not the scale's 14px`
    );
  }
  // **THE PHONE KEEPS THE SECONDS (audit-43 F8).** The measured 390 clock read `08:14` because a
  // stylesheet hid the seconds span; a minute cannot separate two calls eight seconds apart. The
  // whole `HH:MM:SS` is drawn now, with the exact instant in the title.
  if (!/^\d{2}:\d{2}:\d{2}$/.test(activity390.clockText)) {
    throw new Error(`Activity at 390's clock reads ${JSON.stringify(activity390.clockText)}`);
  }
  if (activity390.secondsDisplay === 'none' || activity390.secondsWidth === 0) {
    throw new Error(
      `Activity at 390 hid the seconds: display ${activity390.secondsDisplay}, ` +
        `${activity390.secondsWidth} px`
    );
  }
  if (!/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} \(/.test(activity390.clockTitle)) {
    throw new Error(`Activity at 390's clock title is ${JSON.stringify(activity390.clockTitle)}`);
  }
  if (activity390.age === 'none') {
    throw new Error('Activity at 390 hid the age from the second line');
  }
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(300));
  step(
    `Activity at 390 has no sideways scroll (${activity390.viewport}/${activity390.scrollWidth}), ` +
      `keeps the 14px verb and the age, folds the filter fields behind the Filters button ` +
      `(${activity390.machineChips} machine chips drawn, ${activity390.oldChips} retired id), and ` +
      `its first record starts at y=${activity390.firstRowTop} above the visible record viewport ` +
      `bottom at y=${activity390.visibleBottom}`
  );
  // The page mounted at phone width keeps the disclosure folded when it widens; a desktop reader
  // reopens the same button (the one disclosure both widths share) before the search leg below.
  const filtersToggle1440 = page.locator('.activity-filters-toggle');
  if ((await filtersToggle1440.getAttribute('aria-expanded')) !== 'true') {
    await filtersToggle1440.click();
  }
  await page.locator('.timeline-search input').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  await waitForAnimationsSettled();

  // **A COUNT'S QUALIFIER MUST BE ITS OWN SET (the thirty-seventh list).** Measured on the live page
  // after typing a search that matched nothing: `0 client calls in this window · spanning 10 h 50 m`
  // — the `0` was the SEARCH-FILTERED count and the span was the UNFILTERED window's, joined by a `·`
  // that read as "the span of the zero", under a head that still said `Today: 876 client calls`. This
  // leg types a no-match search and refuses a count that carries the read's span while the list is
  // narrowed, or that fails to say which set it counted.
  await page.locator('.timeline-search input').fill('zzzz-no-such-call');
  await page.waitForTimeout(waitBudget(600));
  const narrowedNumbers = await page.evaluate(() => {
    const count = document.querySelector('#timeline-clients-window')?.textContent ?? '';
    const empty = [...document.querySelectorAll('main p, main span')]
      .map((element) => (element.textContent ?? '').replace(/\s+/g, ' ').trim())
      .find((text) => /No activity matches/.test(text)) ?? null;
    const head = document.querySelector('.activity-today')?.textContent?.trim() ?? '';
    return { count: count.replace(/\s+/g, ' ').trim(), empty, head, clear: !!document.querySelector('button') };
  });
  if (narrowedNumbers.empty === null) {
    throw new Error('a search that matches nothing draws no empty state');
  }
  if (/ \u00b7 spanning /.test(narrowedNumbers.count)) {
    throw new Error(
      `the narrowed count still carries the whole read's span: "${narrowedNumbers.count}"`
    );
  }
  if (!/matching the search/.test(narrowedNumbers.count)) {
    throw new Error(`the narrowed count does not name its set: "${narrowedNumbers.count}"`);
  }
  step(
    `a no-match search states its own set: "${narrowedNumbers.count}" beside ` +
      `"${narrowedNumbers.empty}", with the day still "${narrowedNumbers.head}"`
  );
  await page.locator('.timeline-search input').fill('');
  await page.waitForTimeout(waitBudget(600));

  step(
    `the header counted ${TODAY_CLIENT} client calls, Activity kept all ${allActivityRows} rows ` +
      `(including this run's live rail write) and Clients only narrowed them to ${ALL_CLIENT}`
  );

  // Activity opens on the timeline; the audit rows are the table view.
  await page.getByRole('tab', { name: 'Table' }).click();
  const auditRow = page.locator('.audit-row').filter({ hasText: 'runs.exec' }).first();
  await auditRow.waitFor({ timeout: waitBudget(10_000) });

  // **ONE FILTER ROW, ONE EXPORT, AND THE TIMELINE'S CLOCK (audit-41 F4).** The measured 1440 card
  // wrapped eight controls into two rows with `Export JSONL` in the first and `Export CSV` in the
  // second, and its When column said `8s ago` for the line the Timeline dated `04:45:03`. The row
  // must be one band (the measured two-row card was 119 px), the export one closed control with
  // both formats inside it, and the cell a real `<time>` with the clock and the age.
  const audit1440 = await page.evaluate(() => {
    const visible = (element) => {
      if (element.getClientRects().length === 0) return false;
      if (typeof element.checkVisibility !== 'function') return true;
      return element.checkVisibility({ checkVisibilityCSS: true, contentVisibilityAuto: true });
    };
    const toolbar = document.querySelector('.audit-toolbar');
    if (!toolbar) return null;
    const controls = [
      ...toolbar.querySelectorAll('.audit-field, .seg, .audit-export-summary')
    ].filter(visible);
    const menus = toolbar.querySelectorAll('details.audit-export-menu');
    const menu = menus[0] ?? null;
    const when = document.querySelector('tr.audit-row td.audit-when');
    const moments = when?.querySelectorAll(':scope > .moment') ?? [];
    const moment = moments.length === 1 ? moments[0] : null;
    const time = moment?.querySelector('time') ?? null;
    return {
      toolbarHeight: Math.round(toolbar.getBoundingClientRect().height),
      controls: controls.length,
      controlTops: [...new Set(controls.map((entry) => Math.round(entry.getBoundingClientRect().top)))],
      menus: menus.length,
      menuClosed: menu ? !menu.open : null,
      formats: menu ? menu.querySelectorAll('button').length : 0,
      outsideExport: [...toolbar.querySelectorAll('button')].filter(
        (button) => !button.closest('.audit-export-menu') && /^Export/.test(button.textContent ?? '')
      ).length,
      momentCount: moments.length,
      whenText: moment?.textContent?.trim() ?? '',
      timeText: time?.textContent?.trim() ?? '',
      timeTitle: time?.getAttribute('title') ?? null,
      dateTime: time?.getAttribute('datetime') ?? null
    };
  });
  console.log(`browser-gate: audit at 1440: ${JSON.stringify(audit1440)}`);
  if (!audit1440) throw new Error('the Table drew no filter row at 1440');
  await assertReadableControls('.audit-toolbar', 'Desktop audit filters'); // A3 may wrap within its record/inspector composition.
  if (audit1440.menus !== 1) {
    throw new Error(`the 1440 toolbar drew ${audit1440.menus} Export controls, not one`);
  }
  if (audit1440.outsideExport !== 0) {
    throw new Error(
      `the 1440 toolbar drew ${audit1440.outsideExport} export button(s) outside the one control`
    );
  }
  if (audit1440.menuClosed !== true || audit1440.formats !== 2) {
    throw new Error(
      `the 1440 Export menu is closed=${audit1440.menuClosed} with ${audit1440.formats} formats`
    );
  }
  if (audit1440.momentCount !== 1) {
    throw new Error(`the When cell drew ${audit1440.momentCount} direct Moment groups, not one`);
  }
  if (!/^\d{2}:\d{2}:\d{2}$/.test(audit1440.timeText)) {
    throw new Error(`the When cell's time reads ${JSON.stringify(audit1440.timeText)}`);
  }
  if (!/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} \(/.test(audit1440.timeTitle ?? '')) {
    throw new Error(
      `the When cell's time carries no exact moment: ${JSON.stringify(audit1440.timeTitle)}`
    );
  }
  if (!audit1440.dateTime || Number.isNaN(Date.parse(audit1440.dateTime))) {
    throw new Error(`the When cell's time carries ${JSON.stringify(audit1440.dateTime)}`);
  }
  // **ONE CLOCK, ONE SPACING (audit-43 F8).** The measured cell read `08:46:18· 8s ago`: the dot
  // was glued to the seconds and the only gap was a margin. The text itself must say the age beside
  // the clock with one space, so a copy, a screen reader or a phone reads the same join.
  if (!(audit1440.whenText ?? '').startsWith(`${audit1440.timeText} · `)) {
    throw new Error(`the When cell glued its age to the clock: ${JSON.stringify(audit1440.whenText)}`);
  }
  if (!/ · .+ (ago|just now)$/.test(audit1440.whenText ?? '')) {
    throw new Error(`the When cell lost the age: ${JSON.stringify(audit1440.whenText)}`);
  }
  if (/\d·/.test(audit1440.whenText ?? '')) {
    throw new Error(`the When cell has no space before the separator: ${JSON.stringify(audit1440.whenText)}`);
  }
  step(
    `at 1440 the filters are one ${audit1440.toolbarHeight} px row with one closed Export menu ` +
      `(${audit1440.formats} formats, none outside it); When is ${audit1440.timeText} with ` +
      `"${audit1440.whenText.replace(audit1440.timeText, '').trim()}" beside it, the exact ` +
      `instant in its title`
  );

  step('opened Activity and its Table view; the run\'s row is the one opened, not the console\'s');
  // The record is disclosed by its own button, so a keyboard reaches it too.
  await auditRow.getByRole('button', { name: /Show the record for/ }).click();
  await page.getByRole('button', { name: 'Open in Runs' }).click();
  await page.getByRole('heading', { name: 'Run history', level: 2 }).waitFor({ timeout: waitBudget(10_000) });
  await page.getByText('r-1', { exact: true }).first().waitFor({ timeout: waitBudget(10_000) });
  if (await page.locator('.terminal-panel').isVisible()) {
    throw new Error('the terminal panel stayed visible on the Runs page');
  }
  step('opened r-1 from its audit line; the terminal panel stayed hidden');
  // RUNS IS THE HISTORY NOW. The exec form moved to Tools, so this page must not carry a second way
  // to run a command; the gate would otherwise keep passing on a page with the old form on it.
  if ((await page.locator('.runs-form, #runs-command').count()) > 0) {
    throw new Error('the Runs page still carries the exec form; it belongs under Tools');
  }

  // **THE DESKTOP HISTORY IS THE TABLE IT WAS.** The phone card below must be a media query, not a
  // second markup path: at 1440 the header is drawn and the first command column is the wide one the
  // audit measured (679 px), with a 57 px row. This is measured before the phone resize so a rule
  // that leaked upward cannot pass.
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(300));
  const runs1440 = await page.evaluate(() => {
    const head = document.querySelector('.runs-history thead');
    const row = document.querySelector('.runs-row');
    const button = row?.querySelector('button.runs-open');
    const headBox = head?.getBoundingClientRect();
    const buttonBox = button?.getBoundingClientRect();
    const rowBox = row?.getBoundingClientRect();
    return {
      viewport: document.documentElement.clientWidth,
      rows: document.querySelectorAll('.runs-row').length,
      headerDisplay: head ? getComputedStyle(head).display : null,
      headerWidth: Math.round(headBox?.width ?? 0),
      headerHeight: Math.round(headBox?.height ?? 0),
      commandWidth: Math.round(buttonBox?.width ?? 0),
      commandHeight: Math.round(buttonBox?.height ?? 0),
      rowHeight: Math.round(rowBox?.height ?? 0),
      documentScrollWidth: document.documentElement.scrollWidth,
      started: (() => {
        const cell = row?.querySelectorAll('td.runs-fact')[2];
        const time = cell?.querySelector('time');
        const box = time?.getBoundingClientRect();
        const age = cell?.querySelector('.hint');
        const ageBox = age?.getBoundingClientRect();
        const value = cell?.querySelector('.runs-started');
        return {
          text: time?.textContent?.trim() ?? null,
          title: time?.getAttribute('title') ?? null,
          datetime: time?.getAttribute('datetime') ?? null,
          visible: time !== null && time !== undefined && (box?.width ?? 0) > 0,
          cellText: cell?.textContent?.trim() ?? null,
          valueText: value?.textContent?.trim() ?? null,
          valueChildren: value?.children.length ?? 0,
          ageHeight: Math.round(ageBox?.height ?? 0)
        };
      })()
    };
  });
  console.log(`browser-gate: runs at 1440: ${JSON.stringify(runs1440)}`);
  if (runs1440.rows !== 2) {
    throw new Error(`the 1440 history drew ${runs1440.rows} rows, not the fixture's 2`);
  }
  await assertReadableControls('.runs-history-pane', 'Desktop run master list');
  const runPlanes1440 = await page.evaluate(() => {
    const list = document.querySelector('.runs-history-pane'), detail = document.querySelector('.runs-detail');
    const a = list?.getBoundingClientRect(), b = detail?.getBoundingClientRect();
    return { list: a ? { left: a.left, right: a.right, width: a.width } : null, detail: b ? { left: b.left, right: b.right, width: b.width } : null,
      selected: document.querySelectorAll('.runs-row-active').length, record: detail?.querySelector('header strong')?.textContent.trim() };
  });
  if (!runPlanes1440.list || !runPlanes1440.detail || runPlanes1440.list.right > runPlanes1440.detail.left + 1 || runPlanes1440.selected !== 1 || runPlanes1440.record !== RUN.id) throw new Error(`Runs lost its selected master/detail planes ${JSON.stringify(runPlanes1440)}`);
  if (runs1440.documentScrollWidth > runs1440.viewport) {
    throw new Error(
      `the 1440 Runs page scrolls sideways: ${runs1440.documentScrollWidth} > ${runs1440.viewport}`
    );
  }
  // **A RUN IS PLACED IN TIME ON THE PAGE THAT INSPECTS IT.** The history said `31m 11s ago` with
  // no title; the Table dates the same class of run with a clock + age and the instant in a title.
  if (
    !runs1440.started.visible ||
    !/^\d{2}:\d{2}:\d{2}$/.test(runs1440.started.text ?? '') ||
    !/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} \(/.test(runs1440.started.title ?? '') ||
    !/\.\d{3}Z$/.test(runs1440.started.datetime ?? '')
  ) {
    throw new Error(`the 1440 Runs Started reads ${JSON.stringify(runs1440.started)}`);
  }
  // **THE 1440 CELL KEEPS THE AGE ON THE CLOCK'S LINE (audit-43 F8).** The measured cell was
  // 140 px wide and the 107 px age wrapped, stranding `ago`; the value is one nowrap wrapper and
  // the join is one literal space on each side of the dot.
  if (
    runs1440.started.valueChildren !== 2 ||
    !/^\d{2}:\d{2}:\d{2} · .+ ago$/.test(runs1440.started.valueText ?? '') ||
    !(runs1440.started.valueText ?? '').startsWith(`${runs1440.started.text} · `) ||
    /\d·/.test(runs1440.started.valueText ?? '') ||
    runs1440.started.ageHeight > 24
  ) {
    throw new Error(`the 1440 Runs Started wraps or glues: ${JSON.stringify(runs1440.started)}`);
  }
  step(
    `at 1440 the Runs history keeps its table: header ${runs1440.headerWidth} px, command ` +
      `${runs1440.commandWidth} px, row ${runs1440.rowHeight} px`
  );
  await page.screenshot({ path: path.join(OUT, '04-activity-run.png') });

  // **AT 390 THE HISTORY IS A CARD LIST, NOT A 320 PX TABLE.** The audited phone drew the command in
  // an 80 px column and broke `powershell.exe -NoProfile …` every few characters, with a 52 px
  // header cell and a 5,660 px column for 20 runs. The card must put the command full width and
  // wrapping, then exit, duration, started and the output sizes as labelled lines, with the header
  // gone and no sideways scroll — while the row's one control stays its command button.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(400));
  const runs390 = await page.evaluate(() => {
    const scroller = document.querySelector('.runs-history');
    const head = document.querySelector('.runs-history thead');
    const headStyle = head ? getComputedStyle(head) : null;
    const headBox = head?.getBoundingClientRect();
    const rows = [...document.querySelectorAll('.runs-row')].map((row) => {
      const button = row.querySelector('button.runs-open');
      const box = button?.getBoundingClientRect();
      const rowBox = row.getBoundingClientRect();
      return {
        command: button?.textContent?.trim() ?? '',
        commandWidth: Math.round(box?.width ?? 0),
        commandHeight: Math.round(box?.height ?? 0),
        commandRight: Math.round(box?.right ?? 0),
        commandBottom: Math.round(box?.bottom ?? 0),
        commandScrollWidth: button?.scrollWidth ?? 0,
        commandClientWidth: button?.clientWidth ?? 0,
        rowWidth: Math.round(rowBox.width),
        labels: [...row.querySelectorAll('.runs-fact-label')].map((label) => ({
          text: label.textContent?.trim() ?? '',
          visible:
            getComputedStyle(label).display !== 'none' && label.getClientRects().length > 0
        })),
        factTops: [...row.querySelectorAll('td.runs-fact')].map((cell) =>
          Math.round(cell.getBoundingClientRect().top)
        ),
        started: (() => {
          const cell = row.querySelectorAll('td.runs-fact')[2];
          const label = cell?.querySelector('.runs-fact-label');
          const time = cell?.querySelector('time');
          const age = cell?.querySelector('.hint');
          const value = cell?.querySelector('.runs-started');
          const labelBox = label?.getBoundingClientRect();
          const timeBox = time?.getBoundingClientRect();
          const ageBox = age?.getBoundingClientRect();
          return {
            clock: time?.textContent?.trim() ?? null,
            cellText: cell?.textContent?.trim() ?? null,
            valueText: value?.textContent?.trim() ?? null,
            valueChildren: value?.children.length ?? 0,
            labelRight: Math.round(labelBox?.right ?? 0),
            timeLeft: Math.round(timeBox?.left ?? 0),
            ageLeft: Math.round(ageBox?.left ?? 0),
            timeTop: Math.round(timeBox?.top ?? 0),
            ageTop: Math.round(ageBox?.top ?? 0),
            ageHeight: Math.round(ageBox?.height ?? 0)
          };
        })()
      };
    });
    return {
      viewport: document.documentElement.clientWidth,
      documentScrollWidth: document.documentElement.scrollWidth,
      scrollerScrollWidth: scroller?.scrollWidth ?? 0,
      scrollerClientWidth: scroller?.clientWidth ?? 0,
      headerDisplay: headStyle?.display ?? null,
      headerWidth: Math.round(headBox?.width ?? 0),
      headerHeight: Math.round(headBox?.height ?? 0),
      focusables: document.querySelectorAll(
        '.runs-history button, .runs-history a[href], .runs-history input, .runs-history select, ' +
          '.runs-history textarea, .runs-history [tabindex]:not([tabindex="-1"])'
      ).length,
      rows
    };
  });
  console.log(`browser-gate: runs at 390: ${JSON.stringify(runs390)}`);
  if (runs390.rows.length !== 2) {
    throw new Error(`the 390 history drew ${runs390.rows.length} cards, not the fixture's 2`);
  }
  if (runs390.headerDisplay !== 'none' || runs390.headerWidth > 1 || runs390.headerHeight > 1) {
    throw new Error(
      `the 390 history still draws its header: display ${runs390.headerDisplay}, ` +
        `${runs390.headerWidth}×${runs390.headerHeight}`
    );
  }
  for (const card of runs390.rows) {
    if (card.commandWidth <= 200) {
      throw new Error(
        `the 390 command is only ${card.commandWidth} px wide: ${JSON.stringify(card.command)}`
      );
    }
    if (card.commandRight > runs390.viewport) {
      throw new Error(`the 390 command is outside the viewport at ${card.commandRight} px`);
    }
    if (card.commandWidth < card.rowWidth - 40) {
      throw new Error(
        `the 390 command is ${card.commandWidth} px in a ${card.rowWidth} px card, not full width`
      );
    }
    if (card.commandScrollWidth > card.commandClientWidth + 1) {
      throw new Error(
        `the 390 command is ${card.commandScrollWidth} px in a ${card.commandClientWidth} px box; ` +
          `it is cut instead of wrapped`
      );
    }
    if (card.labels.map((label) => label.text).join('|') !== 'Exit|Duration|Started|stdout / stderr') {
      throw new Error(
        `the 390 card's fact labels are ${JSON.stringify(card.labels.map((label) => label.text))}`
      );
    }
    if (card.labels.some((label) => !label.visible)) {
      throw new Error(`a 390 fact label is not visible: ${JSON.stringify(card.labels)}`);
    }
    // **THE AGE IS IN THE VALUE CELL, NOT THE LABEL'S COLUMN (audit-43 F8).** The measured 390
    // card put the hint at x=48, under `Started` at x=160, beginning the line with a dangling `·`
    // because it was the `<td>` grid's third child. The wrapper gives the grid a label and one
    // value; the age must sit right of the label and on the clock's own line.
    if (!/^\d{2}:\d{2}:\d{2}$/.test(card.started.clock ?? '')) {
      throw new Error(`the 390 card's Started reads ${JSON.stringify(card.started.clock)}`);
    }
    if (
      card.started.valueChildren !== 2 ||
      !/^\d{2}:\d{2}:\d{2} · .+ ago$/.test(card.started.valueText ?? '') ||
      !(card.started.valueText ?? '').startsWith(`${card.started.clock} · `) ||
      /\d·/.test(card.started.valueText ?? '') ||
      card.started.ageLeft <= card.started.labelRight ||
      Math.abs(card.started.ageTop - card.started.timeTop) > 6 ||
      card.started.ageHeight > 24
    ) {
      throw new Error(`the 390 card's Started is not one value cell: ${JSON.stringify(card.started)}`);
    }
    if (card.started.ageLeft <= card.started.timeLeft) {
      throw new Error(`the 390 card's age is not beside its clock: ${JSON.stringify(card.started)}`);
    }
    if (card.factTops.length !== 4 || card.factTops.some((top) => top < card.commandBottom)) {
      throw new Error(
        `the 390 card does not put its facts below the command: ${JSON.stringify({
          commandBottom: card.commandBottom,
          factTops: card.factTops
        })}`
      );
    }
  }
  // The long fixture command is the audit's shape: it must wrap onto more than one line, not be
  // clipped or broken by the card.
  const longCard = runs390.rows[0];
  if (longCard.commandHeight < 30) {
    throw new Error(`the 390 long command is ${longCard.commandHeight} px tall; it did not wrap`);
  }
  if (runs390.documentScrollWidth > runs390.viewport) {
    throw new Error(
      `the 390 Runs page scrolls sideways: ${runs390.documentScrollWidth} > ${runs390.viewport}`
    );
  }
  if (runs390.scrollerScrollWidth > runs390.scrollerClientWidth) {
    throw new Error(
      `the 390 history scrolls sideways: ${runs390.scrollerScrollWidth} > ${runs390.scrollerClientWidth}`
    );
  }
  // ONE TAB STOP PER ROW, THE COMMAND: the labels are text, not controls, and the card adds no
  // second way to open a record.
  if (runs390.focusables !== runs390.rows.length) {
    throw new Error(
      `the 390 history has ${runs390.focusables} focusable elements for ${runs390.rows.length} rows`
    );
  }
  // The screenshot is the evidence; scroll the cards into the frame (the measured record above is
  // open and taller than the phone).
  await page.locator('.runs-history').scrollIntoViewIfNeeded();
  await page.waitForTimeout(waitBudget(200));
  await page.screenshot({ path: path.join(OUT, '04b-runs-390.png') });
  step(
    `at 390 the Runs history is ${runs390.rows.length} cards: commands ` +
      `${runs390.rows.map((card) => `${card.commandWidth}×${card.commandHeight}`).join(', ')} px ` +
      `with ${runs390.rows[0].labels.length} labelled facts each, header hidden, no sideways scroll`
  );

  // **THE RECORD PAINTS A SHORT COMMAND, NOT 4,590 CHARACTERS OF BASE64.** Audit 36 F3 measured the
  // full `-EncodedCommand` line at 1,190 px of a 1,551 px card at 1440 and 1,866 px of 2,299 px at
  // 390, with Exit/Duration/Started beginning at y 1,393/2,114 — the facts were below the first
  // screen at both widths. The record must put the facts first, paint the short form with the count
  // it hides, and keep the exact full line behind one `Show full command` toggle.
  const recordMetrics = (startedAt) =>
    page.evaluate((startedAt) => {
      const card = document.querySelector('.runs-detail');
      const command = document.querySelector('#runs-detail-command-text');
      const facts = card?.querySelector('dl.facts');
      const startedTime = facts?.querySelector('time[datetime]');
      const fact = (label) => {
        const dt = [...(facts?.querySelectorAll('dt') ?? [])].find(
          (node) => node.textContent === label
        );
        const dd = dt?.nextElementSibling;
        const box = dd?.getBoundingClientRect();
        return box
          ? {
              text: (dd?.textContent ?? '').trim(),
              top: Math.round(box.top),
              bottom: Math.round(box.bottom)
            }
          : null;
      };
      const cardBox = card?.getBoundingClientRect();
      const commandBox = command?.getBoundingClientRect();
      const toggle = document.querySelector('.runs-detail-command-more button');
      return {
        // The Started fact is an instant, not an age: the `<time>`'s text is the local day and
        // clock, `dateTime` is the exact UTC instant and `title` carries both clocks.
        started: {
          text: (startedTime?.textContent ?? '').trim(),
          dateTime: startedTime?.getAttribute('datetime') ?? null,
          title: startedTime?.getAttribute('title') ?? null,
          exact: new Date(startedAt).toISOString()
        },
        viewport: { width: window.innerWidth, height: window.innerHeight },
        card: cardBox
          ? { top: Math.round(cardBox.top), height: Math.round(cardBox.height) }
          : null,
        command: commandBox
          ? {
              top: Math.round(commandBox.top),
              height: Math.round(commandBox.height),
              text: command?.textContent ?? ''
            }
          : null,
        facts: { exit: fact('Exit'), duration: fact('Duration'), started: fact('Started') },
        toggle: toggle?.textContent ?? null,
        expanded: toggle?.getAttribute('aria-expanded') ?? null
      };
    }, startedAt);
  const factsAboveCommand = () =>
    page.evaluate(() => {
      const facts = document.querySelector('.runs-detail dl.facts');
      const command = document.querySelector('#runs-detail-command-text');
      return Boolean(
        facts &&
          command &&
          facts.compareDocumentPosition(command) & Node.DOCUMENT_POSITION_FOLLOWING
      );
    });
  const checkRecord = (where, record) => {
    if (!record.card || !record.command) {
      throw new Error(`${where}: the record or its command did not draw`);
    }
    if (record.command.text !== LONG_SHORT) {
      throw new Error(
        `${where}: the record paints ${JSON.stringify(record.command.text.slice(0, 60))}… ` +
          `(${record.command.text.length} chars), not the short command`
      );
    }
    if (record.toggle !== 'Show full command' || record.expanded !== 'false') {
      throw new Error(
        `${where}: the command toggle is ${JSON.stringify({ toggle: record.toggle, expanded: record.expanded })}`
      );
    }
    if (record.command.height > 120) {
      throw new Error(`${where}: the short command is ${record.command.height} px tall`);
    }
    for (const [name, fact] of Object.entries(record.facts)) {
      if (!fact) throw new Error(`${where}: the ${name} fact did not draw`);
      if (fact.top < 0 || fact.bottom > record.viewport.height) {
        throw new Error(
          `${where}: ${name} is at y ${fact.top}..${fact.bottom} in a ${record.viewport.height} px viewport`
        );
      }
      if (fact.bottom > record.command.top) {
        throw new Error(`${where}: ${name} is y ${fact.bottom}, below the command at ${record.command.top}`);
      }
    }
    if (!record.facts.exit.text.startsWith('exit ')) {
      throw new Error(`${where}: the exit fact is ${JSON.stringify(record.facts.exit.text)}`);
    }
    // **THE START IS AN INSTANT.** Audit 36 F6 measured `21m 04s ago` become `21m 11s ago` six
    // seconds later, with no title or datetime. The `<time>` now carries the exact UTC in
    // `dateTime`, both clocks in its title, the local day and clock as its text, and the age beside
    // it — at both widths.
    if (!record.started.dateTime || !record.started.title || !record.started.text) {
      throw new Error(`${where}: the Started fact draws no <time> with dateTime/title`);
    }
    if (record.started.dateTime !== record.started.exact) {
      throw new Error(
        `${where}: Started dateTime is ${JSON.stringify(record.started.dateTime)}, not ${record.started.exact}`
      );
    }
    if (!record.started.title.includes(`(${record.started.exact})`)) {
      throw new Error(
        `${where}: Started title is ${JSON.stringify(record.started.title)}, not the exact instant`
      );
    }
    // The visible text is `YYYY-MM-DD HH:MM` in whatever timezone the browser runs, not a locale
    // form; the age is the fact beside it, not instead of it.
    if (!/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/.test(record.started.text)) {
      throw new Error(`${where}: Started text is ${JSON.stringify(record.started.text)}`);
    }
    if (!record.facts.started.text.startsWith(`${record.started.text} · `)) {
      throw new Error(
        `${where}: Started reads ${JSON.stringify(record.facts.started.text)}, not the instant and the age beside it`
      );
    }
    if (!record.facts.started.text.endsWith(' ago')) {
      throw new Error(`${where}: Started carries no age: ${JSON.stringify(record.facts.started.text)}`);
    }
  };
  const expandRecord = async (where) => {
    await page.getByRole('button', { name: 'Show full command' }).click();
    await page.waitForTimeout(waitBudget(150));
    const expanded = await recordMetrics(LONG_RUN.started_at_ms);
    if (expanded.command?.text !== LONG_LINE) {
      throw new Error(
        `${where}: Show full command painted ${expanded.command?.text.length} chars, not ${LONG_LINE.length}`
      );
    }
    if (expanded.toggle !== 'Hide full command' || expanded.expanded !== 'true') {
      throw new Error(
        `${where}: the expanded toggle is ${JSON.stringify({
          toggle: expanded.toggle,
          expanded: expanded.expanded
        })}`
      );
    }
    if (!(await factsAboveCommand())) {
      throw new Error(`${where}: the full command is not after the facts in the DOM`);
    }
    await page.getByRole('button', { name: 'Hide full command' }).click();
    await page.waitForTimeout(waitBudget(100));
  };

  const longOpener = page
    .locator('.runs-row')
    .filter({ hasText: 'powershell.exe' })
    .getByRole('button');
  await longOpener.click();
  await page.getByRole('button', { name: 'Show full command' }).waitFor({ timeout: waitBudget(10_000) });
  await page.evaluate(() => document.querySelector('.runs-detail')?.scrollIntoView({ block: 'start' }));
  await page.waitForTimeout(waitBudget(300));
  const record390 = await recordMetrics(LONG_RUN.started_at_ms);
  checkRecord('390', record390);
  await page.screenshot({ path: path.join(OUT, '04c-runs-record-390.png') });

  // **THE INSTANT DOES NOT MOVE.** The audit's record read `21m 04s ago` and `21m 11s ago` six
  // seconds apart. Refresh re-reads the history and re-renders the record (so the age is read
  // again); the `<time>`'s text, dateTime and title must be exactly what they were.
  await page.getByRole('button', { name: 'Refresh history' }).click();
  await page.waitForTimeout(waitBudget(1_200));
  const record390Again = await recordMetrics(LONG_RUN.started_at_ms);
  if (JSON.stringify(record390Again.started) !== JSON.stringify(record390.started)) {
    throw new Error(
      `the Started instant moved on refresh: ${JSON.stringify(record390.started)} -> ` +
        JSON.stringify(record390Again.started)
    );
  }
  step(
    `the record's Started is the instant ${record390.started.text} ` +
      `(${record390.started.dateTime} in dateTime, ${JSON.stringify(record390.started.title)} in ` +
      `its title) and reads ${JSON.stringify(record390.facts.started.text)} before and after the ` +
      `1.2 s refresh`
  );
  await expandRecord('390');

  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(400));
  await page.evaluate(() => document.querySelector('.runs-detail')?.scrollIntoView({ block: 'start' }));
  await page.waitForTimeout(waitBudget(250));
  const record1440 = await recordMetrics(LONG_RUN.started_at_ms);
  checkRecord('1440', record1440);
  await page.screenshot({ path: path.join(OUT, '04d-runs-record-1440.png') });
  await expandRecord('1440');
  step(
    `the long record paints a ${record390.command.height}/${record1440.command.height} px short ` +
      `command with Exit/Duration/Started above it at y ` +
      `${record1440.facts.exit.top}/${record1440.facts.duration.top}/${record1440.facts.started.top} ` +
      `(1440) and ${record390.facts.exit.top}/${record390.facts.duration.top}/${record390.facts.started.top} ` +
      `(390), all on the first screen; the full 4,590 characters are behind Show full command`
  );
  console.log(
    `browser-gate: long record at 1440: ${JSON.stringify(record1440)}; at 390: ${JSON.stringify(record390)}`
  );

  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(300));

  // RECOVERY CASE (Task 9, Runs leg). The uncertain runs.exec answer from the Overview leg is not
  // re-run here: the operator presses "Check status" once, and the bounded read answers `unknown`.
  // The status panel must say "not confirmed" in a warning chip, with no exit and no success word,
  // and the button must stay offered so a person — not a timer — decides whether to ask again.
  const checkButton = page
    .locator('.runs-detail .actions')
    .getByRole('button', { name: 'Check status', exact: true });
  // A record replacement is brief (`detailId` disables the action while runs.get is pending); wait
  // for the settled record rather than sampling a transient pending frame.
  await page.waitForFunction(
    () => {
      const button = [...document.querySelectorAll('.runs-detail .actions button')].find(
        (node) => node.textContent?.trim() === 'Check status'
      );
      return button !== undefined && !button.disabled;
    },
    undefined,
    { timeout: waitBudget(10_000) }
  );
  const checkButtons = await checkButton.count();
  const checkDisabled = await checkButton.isDisabled();
  if (checkButtons !== 1 || checkDisabled) {
    throw new Error(
      `the Runs record offered ${checkButtons} "Check status" action(s), disabled=${checkDisabled}`
    );
  }
  await checkButton.click();
  const statusPanel = page.locator('.runs-detail section.runs-status');
  await statusPanel.waitFor({ timeout: waitBudget(10_000) });
  const statusText = (await statusPanel.innerText()).replace(/\s+/g, ' ').trim();
  if (!/not confirmed/i.test(statusText)) {
    throw new Error(`the status panel did not say "not confirmed": "${statusText}"`);
  }
  // The fixed limitation hint legitimately warns that an unknown result is "never a success ... or
  // a zero exit"; what is forbidden is a *claim* of one. The chip and the exit line are that claim.
  if (
    /Observed exit|completed with exit|exited 0|The run failed with a non-zero exit/i.test(statusText)
  ) {
    throw new Error(`an unknown status borrowed success or exit wording: "${statusText}"`);
  }
  const chips = await statusPanel.locator('p.chip').allTextContents();
  if (chips.length !== 1 || chips[0] !== 'The result is not confirmed') {
    throw new Error(`the unknown verdict chip reads ${JSON.stringify(chips)}, not a neutral "not confirmed"`);
  }
  if ((await statusPanel.locator('p.chip-warn').count()) !== 1) {
    throw new Error('the unknown status was not drawn as a neutral warning chip');
  }
  // THE WHOLE DISCLOSURE, NOT A SECOND CAVEAT: one paragraph from the same contract, in the same
  // fixed order, sitting beside the short state sentence. The fixture's status is `unknown`.
  const historyDetails = statusPanel.locator('[data-run-limit="history"]');
  const historyDetailCount = await historyDetails.count();
  if (historyDetailCount !== 1) {
    throw new Error(
      `the history status card drew ${historyDetailCount} disclosure paragraph(s), not one`
    );
  }
  const historyDetail = (await historyDetails.innerText()).replace(/\s+/g, ' ').trim();
  const stableSentence = RUN_LIMIT_FIXTURE.stable.unknown;
  const variantSentences = [
    RUN_LIMIT_FIXTURE.variants.dedupe[RUN_LIMIT_VARIANTS.dedupe],
    RUN_LIMIT_FIXTURE.variants.exit[RUN_LIMIT_VARIANTS.exit],
    RUN_LIMIT_FIXTURE.variants.worker[RUN_LIMIT_VARIANTS.worker]
  ];
  if (!historyDetail.includes(stableSentence)) {
    throw new Error('the history disclosure omitted the resolved unknown stable sentence');
  }
  const missingVariantSentences = variantSentences.filter(
    (sentence) => !historyDetail.includes(sentence)
  );
  if (missingVariantSentences.length !== 0) {
    throw new Error(
      `the history disclosure omitted ${missingVariantSentences.length} resolved variant sentence(s)`
    );
  }
  step(
    `the history status card's one [data-run-limit="history"] paragraph carries the stable ` +
      `sentence plus dedupe=${RUN_LIMIT_VARIANTS.dedupe} exit=${RUN_LIMIT_VARIANTS.exit} ` +
      `worker=${RUN_LIMIT_VARIANTS.worker} from the one contract`
  );
  if ((await statusPanel.locator('.runs-status-exit').count()) !== 0) {
    throw new Error('an unknown status drew an observed exit line');
  }
  if ((await checkButton.count()) !== 1) {
    throw new Error('the "Check status" action disappeared after an honest unknown answer');
  }
  if (statusReads !== 1) {
    throw new Error(`one status press made ${statusReads} bounded runs.status reads, not one`);
  }
  // The caveat is fixed copy: it carries no operator token, no command payload, no host path and
  // no observed exit — the recovery leg stays one read, not a second output channel.
  const statusPanelText = await statusPanel.innerText();
  for (const leak of [TOKEN, LONG_PAYLOAD, LONG_LINE, 'C:\\', '/tmp/status-check', 'Observed exit']) {
    if (statusPanelText.includes(leak)) {
      throw new Error(`the status panel leaked a token, command, path or exit: ${JSON.stringify(leak)}`);
    }
  }
  step(
    `the disclosure carried no token, command, path or observed exit and the one press made ` +
      `${statusReads} bounded runs.status read`
  );
  step(
    `Check status on the uncertain run answered once and drew "${statusText}" in a warning chip ` +
      'with no exit or success wording'
  );

  // ONE TAB FOR WHAT THE MACHINE CAN DO. The run form, the catalogue and the plugin list are the
  // same answer, so the gate checks all three render on the same page before it moves on — and that
  // the form, the most-used write, is drawn before the 46-deep catalogue a person would scroll past.
  await page.getByRole('button', { name: 'Tools' }).click();
  await page.getByRole('heading', { name: 'Tools', exact: true, level: 2 }).waitFor({ timeout: waitBudget(10_000) });
  await page.locator('.tool-row').first().waitFor({ timeout: waitBudget(10_000) });
  await page.locator('.plugin-name').filter({ hasText: 'Hello' }).first().waitFor({ timeout: waitBudget(10_000) });
  const toolsText = await page.locator('.tools-tab').innerText();
  if (!toolsText.includes('Tools on this machine') || !toolsText.includes('plugins.list')) {
    throw new Error('the Tools tab did not draw the catalogue');
  }
  // **THE CATALOGUE'S SENTENCES ARE READABLE (the twenty-eighth list, item 2).** Measured before
  // this leg: 12 of 46 descriptions were truncated at 1440 and 44 of 46 at 390, because the row cut
  // them to one line with an ellipsis and offered no way to read the rest — 5,936 px of text lost at
  // 1440 and 22,898 px at 390. The row now clamps to two lines, so the gate counts how many are
  // still cut SHORTER than their text and fails if the one-line shape returns.
  const catalogueClamp = async (width) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.waitForTimeout(waitBudget(400));
    return page.evaluate(() => {
      const folded = [...document.querySelectorAll('.tool-description')];
      const cutToOne = folded.filter(
        (element) => element.scrollHeight > element.clientHeight + 2 && element.clientHeight <= 22
      );
      const clampedToTwo = folded.filter((element) => element.clientHeight > 22);
      return {
        width: window.innerWidth,
        descriptions: folded.length,
        cutToOne: cutToOne.length,
        clampedToTwo: clampedToTwo.length,
        tallest: folded.reduce((max, element) => Math.max(max, element.clientHeight), 0)
      };
    });
  };
  const clamp1280 = await catalogueClamp(1280);
  const clamp390 = await catalogueClamp(390);
  if (clamp1280.cutToOne !== 0 || clamp390.cutToOne !== 0) {
    throw new Error(
      `a description is still cut to one line: ${JSON.stringify({ clamp1280, clamp390 })}`
    );
  }
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(300));
  // The gate's own catalogue has eight short descriptions, so this leg proves the SHAPE (nothing is
  // cut to one line) rather than the count; the count is measured on the operator's 46-tool page in
  // the live check, where the long sentences actually live.
  step(
    `the catalogue's descriptions are never cut to one line: ${clamp1280.descriptions} rows at ` +
      `1280, ${clamp390.descriptions} at 390, tallest ${clamp1280.tallest}/${clamp390.tallest}px`
  );

  const runSection = page.locator('section[aria-labelledby="tools-run"]');
  await runSection
    .getByRole('heading', { name: 'Run a command on this machine', exact: true })
    .waitFor({ timeout: waitBudget(10_000) });
  if ((await runSection.locator('#runs-command').count()) === 0) {
    throw new Error('the exec form is not under Tools');
  }
  const runFirst = await page.evaluate(() => {
    const form = document.querySelector('section[aria-labelledby="tools-run"]');
    const catalogue = document.querySelector('section[aria-labelledby="tools-on-this-machine"]');
    return (
      form !== null &&
      catalogue !== null &&
      (form.compareDocumentPosition(catalogue) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
    );
  });
  if (!runFirst) {
    throw new Error('the Tools tab draws the catalogue before the exec form');
  }
  // THE EXAMPLE IS ONE THE MACHINE CAN RUN (C8). The old `echo hello` was a shell builtin typed
  // into argv mode: the device answered "runs.exec: program not found" in 4 ms. The fixture's OS
  // fact says Windows, so the field must name cmd.exe — a program in System32, not a builtin.
  const runExample = (await runSection.locator('#runs-command').getAttribute('placeholder')) ?? '';
  if (runExample !== 'cmd.exe /c echo hello') {
    throw new Error(`the run form's example is "${runExample}" on a Windows device`);
  }
  step(
    'opened Device → Tools; the run form precedes the catalogue, the plugin list and the exec form are one answer'
  );
  step(`the run form's example is "${runExample}", a program this Windows machine has`);
  await page.screenshot({ path: path.join(OUT, '05-tools.png') });

  // **ITEM 5: THE MACHINE TAB DOES NOT RE-STATE THE BUILD.** The header says `Running · v0.3.42`
  // once; the measured `build 0.3.42 · online` here was a third copy. The status line is labelled
  // now, and the update card is where the update story is written.
  await page.locator('nav.device-tabs').getByRole('button', { name: 'Machine', exact: true }).click();
  await page.getByRole('heading', { name: 'Machine operations', exact: true, level: 2 }).waitFor({ timeout: waitBudget(10_000) });
  // **THE PROCESS TABLE'S MOST REPEATED CONTROL IS NOT "KILL" (the twenty-eighth list, item 3).**
  // Measured on the operator's machine: 235 rows, **222 `Kill` buttons** at 33 x 28 px, so the
  // Machine page's commonest control was the destructive one and it was under the phone's 44 px
  // target. A row offers its `⋯` menu now, and Kill lives inside it.
  // The list is a device CALL, not a render: wait for the table before measuring it, or the leg
  // reads an empty page and calls that a missing menu (measured: it passed three times in a row and
  // then failed once under load).
  await page
    .locator('.system-table tbody tr td.system-pid')
    .first()
    .waitFor({ timeout: waitBudget(10_000) });
  const processKills = await page.evaluate(() => {
    const rows = [...document.querySelectorAll('tbody tr')].filter((row) =>
      row.querySelector('.system-pid')
    );
    const killCells = [...document.querySelectorAll('td.system-kill-cell')];
    // A cell's Kill button lives INSIDE a closed `<details>`: jsdom and Chrome both keep it in the
    // DOM, so the measurement is "is this button a bare one the row draws", not "does it exist".
    const bareKill = killCells.filter((cell) => {
      const button = cell.querySelector('button');
      return button !== null && button.closest('details.row-menu') === null;
    }).length;
    const menus = killCells.filter((cell) => cell.querySelector('details.row-menu')).length;
    const protectedCells = killCells.filter(
      (cell) => (cell.textContent ?? '').trim() === 'Protected'
    ).length;
    return { rows: rows.length, bareKill, menus, protectedCells };
  });
  if (processKills.bareKill !== 0) {
    throw new Error(
      `the process table draws ${processKills.bareKill} bare Kill buttons; the action is a row menu`
    );
  }
  if (processKills.menus === 0) {
    throw new Error('the process table draws no row menu for its killable processes');
  }
  step(
    `the process table offers ${processKills.menus} row menus and ${processKills.protectedCells} ` +
      `protected rows, with ${processKills.bareKill} bare Kill buttons`
  );
  // The row menu is the process table's most repeated control, so the census reads it at the phone
  // width as well: a `⋯` that is 40x40 there is not a target, however tidy the desktop is.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(300));
  await assertTouchTargets('.system-table', 'Phone process table', { strict: ['.row-menu > summary'] });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(300));

  const machinePageText = await page.locator('.system-page').innerText();
  // THE OLD SENTENCE, NOT ANY "BUILD". `build 0.3.42 · online` was the repeated status; the repair
  // task row below names the build as the one that did not report a fact (audit-42 F7), which is a
  // different claim and is asserted on its own row.
  if (/build \d+\.\d+\.\d+/.test(machinePageText)) {
    throw new Error('the Machine tab repeated the build the header already shows');
  }
  const statusLine = (await page.locator('.system-status').innerText()).trim();
  if (statusLine !== 'Status · online') {
    throw new Error(`the Machine tab's status line read "${statusLine}"`);
  }
  // **AN ABSENT REPAIR TASK IS NOT AN ABSENT TASK (audit-42 F7).** The fixture's online machine
  // carries no `repair_task` fact — the measured 84T on 0.3.291 shape — so the row must say the
  // build did not report it, name the running version, and never say `not registered` for an
  // answer the console did not read.
  const repairTaskRow = await page.evaluate(() => {
    const row = [...document.querySelectorAll('.facts.host > div')].find(
      (entry) => entry.querySelector('dt')?.textContent?.trim() === 'Repair task'
    );
    if (!row) return null;
    const value = row.querySelector('dd');
    return { text: value?.textContent?.trim() ?? '', muted: value?.classList.contains('muted') ?? false };
  });
  if (!repairTaskRow) {
    throw new Error('the Machine tab drew no Repair task row for an online machine without the fact');
  }
  if (repairTaskRow.text !== 'not reported by this build (v0.3.42)') {
    throw new Error(`the Machine tab's Repair task row read ${JSON.stringify(repairTaskRow.text)}`);
  }
  if (!repairTaskRow.muted) {
    throw new Error('the Machine tab did not mark the absent Repair task row as absent');
  }
  step(`the Repair task row says "${repairTaskRow.text}" for the fixture's online build`);
  // **THE MACHINE PAGE NAMES WHAT THE MACHINE IS (audit-44 F8).** The frame's OS, architecture and
  // core count are one line above Memory; the measured page started at Memory and never said.
  const platformRow = await page.evaluate(() => {
    const row = [...document.querySelectorAll('.facts.host > div')].find(
      (entry) => entry.querySelector('dt')?.textContent?.trim() === 'Platform'
    );
    return row?.querySelector('dd')?.textContent?.trim() ?? null;
  });
  if (platformRow !== 'Windows 11 · x86_64 · 12 cores') {
    throw new Error(`the Machine tab's platform line read ${JSON.stringify(platformRow)}`);
  }
  step(`the Machine tab names the platform: "${platformRow}"`);
  // **THE DEVICE'S OWN UPDATE STORY IS THE PANEL'S GRID, NOT A GREY PARAGRAPH (audit-40 F3).** The
  // card states one fact per labelled row — the panel's `Last target` / `Last outcome` / `Last
  // result` / `Last check` vocabulary — and the running row carries the release comparison. The
  // fixture's applied answer is a refusal to 0.3.43, so the applied version is not what runs and
  // the grid leads with `Running`; the target is the refused one.
  const updateRows = await page.evaluate(() => {
    const grid = document.querySelector('.system-update dl');
    if (!grid) return null;
    return Array.from(grid.querySelectorAll(':scope > div')).map((row) => ({
      label: row.querySelector('dt')?.textContent?.trim() ?? '',
      value: row.querySelector('dd')?.textContent?.trim() ?? ''
    }));
  });
  if (!updateRows) {
    throw new Error('the Machine tab did not draw the update card');
  }
  const expectedRows = ['Running', 'Last target', 'Last outcome', 'Last result', 'Last check', 'Channel'];
  const labels = updateRows.map((row) => row.label);
  if (labels.join('|') !== expectedRows.join('|')) {
    throw new Error(`the update card's rows read ${JSON.stringify(labels)}`);
  }
  const rowValue = (label) => updateRows.find((row) => row.label === label)?.value ?? '';
  if (rowValue('Running') !== '0.3.42 · behind the release 0.3.280') {
    throw new Error(`the update card's Running row read "${rowValue('Running')}"`);
  }
  if (rowValue('Last target') !== '0.3.43') {
    throw new Error(`the update card's Last target row read "${rowValue('Last target')}"`);
  }
  if (rowValue('Last outcome') !== 'refused') {
    throw new Error(`the update card's Last outcome row read "${rowValue('Last outcome')}"`);
  }
  if (!rowValue('Last result') || !rowValue('Last check')) {
    throw new Error('the update card did not date its result and its check');
  }
  if (rowValue('Channel') !== 'stable') {
    throw new Error(`the update card's Channel row read "${rowValue('Channel')}"`);
  }
  // **ONE VERSION, AND THE RELEASE IT IS PLACED AGAINST.** The verdict row names the running build
  // once and the release once; no other row repeats the running version.
  const cardText = updateRows.map((row) => row.value).join(' · ');
  if ((cardText.match(/0\.3\.42/g) ?? []).length !== 1) {
    throw new Error(`the update card repeats the running version: "${cardText}"`);
  }
  if ((cardText.match(/0\.3\.280/g) ?? []).length !== 1) {
    throw new Error(`the update card repeats the release version: "${cardText}"`);
  }
  // **ONE MACHINE HAS ONE CURRENCY (the thirty-fourth list).** Measured on the operator's page: one
  // machine read `behind 0.3.292` in Needs attention and `current (the release)` on its own tab, in
  // one visit — Home measured against the fleet's newest build and the tab against the installer.
  // The card computes Home's target now; this leg checks the Running row's sentence names a target at
  // least as new as the fleet's newest, and that it states a comparison at all.
  const sameCurrency = await page.evaluate(() => {
    const row = [...document.querySelectorAll('.system-update dl > div')].find(
      (entry) => entry.querySelector('dt')?.textContent?.trim() === 'Running'
    );
    return {
      text: row?.querySelector('dd')?.textContent?.trim() ?? '',
      fleetNewest: [...document.querySelectorAll('.fleet-table tbody .fleet-build')]
        .map((node) => (node.textContent ?? '').trim().replace(/^v/, ''))
        .filter(Boolean)
    };
  });
  if (!/behind|ahead|current|release unknown/.test(sameCurrency.text)) {
    throw new Error(`the update card's Running row states no comparison: "${sameCurrency.text}"`);
  }
  const parseOne = (value) => value.split('.').map(Number);
  const compareTwo = (a, b) => {
    for (let i = 0; i < Math.max(a.length, b.length); i += 1) {
      const diff = (a[i] ?? 0) - (b[i] ?? 0);
      if (diff !== 0) return diff;
    }
    return 0;
  };
  const targets = (sameCurrency.text.match(/\d+\.\d+\.\d+/g) ?? []).map(parseOne);
  const fleet = sameCurrency.fleetNewest.map(parseOne);
  const newest = fleet.sort(compareTwo).pop();
  if (targets.length >= 2 && newest) {
    const target = targets[targets.length - 1];
    if (compareTwo(target, newest) < 0) {
      throw new Error(
        `the update card measures against ${target.join('.')}, older than the fleet's newest ` +
          `${newest.join('.')}: "${sameCurrency.text}"`
      );
    }
  }
  step(
    `the update card compares against the same currency Home does: "${sameCurrency.text}"`
  );

  step(
    `the Machine tab draws the update card as labelled rows: ${updateRows
      .map((row) => `${row.label} ${row.value}`)
      .join(' · ')}`
  );
  // **THE START LINE STATES WHEN, NOT WHICH BUILD.** The topbar chip states `Running · v0.3.42`
  // and the card's first row carries the release comparison; the same number a third time beside
  // them was the measured repetition (audit-43 F7). The exact instant stays in the title.
  const machineStart = (await page.locator('.started-line').innerText()).trim();
  if (machineStart !== 'started 1h ago') {
    throw new Error(`the Machine tab's start line read "${machineStart}"`);
  }
  const machineStartTitle = (await page.locator('.started-line').getAttribute('title')) ?? '';
  if (!machineStartTitle.includes(`(${new Date(NOW - 60 * 60_000).toISOString()})`)) {
    throw new Error(`the Machine start title "${machineStartTitle}" does not carry the exact instant`);
  }
  step(`the Machine tab states "${machineStart}" with its exact instant in the title`);
  // **THE RETURN SAYS HOW LONG THE MACHINE WAS GONE (audit-44 F12).** The channel pair is the
  // console's own proof: the close and the reopen 41 minutes later. It sits beside the start, so the
  // page that reads `started 1h ago` also says the machine was away before it.
  const machineRecovery = (await page.locator('.recovery-line').innerText()).trim();
  if (machineRecovery !== 'back after 41m') {
    throw new Error(`the Machine tab's recovery line read "${machineRecovery}"`);
  }
  const recoveryTitle = (await page.locator('.recovery-line').getAttribute('title')) ?? '';
  if (!recoveryTitle.includes(`(${new Date(NOW - 2 * 60 * 60_000).toISOString()})`)) {
    throw new Error(`the recovery title "${recoveryTitle}" does not carry the exact return`);
  }
  if ((await page.locator('.recovery-line').getAttribute('data-recovery-source')) !== 'console') {
    throw new Error('the recovery line does not name the console as its record');
  }
  step(`the Machine tab says how long the machine was away before this start: ${machineRecovery}`);

  // **THE CONSOLE LINK'S ATTEMPT AND THE LOCAL CHECK ARE NAMED.** The device's own retry note
  // reached the console, so the Machine tab draws its count and the device's reason; and because the
  // console has no update-check tool, the page names the panel's own control instead of offering one.
  const machineChannel = (await page.locator('.system-channel').innerText()).trim();
  const attemptSentence =
    "The machine's last console attempt: retried after 1 failed attempt — " +
    'the console accepted the channel and then dropped it.';
  if (machineChannel !== attemptSentence) {
    throw new Error(`the Machine tab's console-link line read "${machineChannel}"`);
  }
  const machineCheck = (await page.locator('.system-check').innerText()).trim();
  if (
    !machineCheck.includes('no update-check tool') ||
    !machineCheck.includes('"Check for updates now"')
  ) {
    throw new Error(`the Machine tab's check line read "${machineCheck}"`);
  }
  step('the Machine tab names the console link\'s last attempt and the panel\'s local check');
  step('the Machine tab states reachability as Status · online, and its start line states only when it started');

  // **THE CARD AT BOTH WIDTHS, AND THE PHONE KEEPS IT IN THE VIEWPORT.** The panel's grid is one
  // label/value row per fact; at 390 the rows wrap rather than pushing the page sideways. These are
  // the two pictures the F3 brief asks for.
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(300));
  const card1440 = await page.evaluate(() => {
    const card = document.querySelector('.system-update');
    const first = card?.querySelector('dl > div');
    const box = (element) =>
      element
        ? {
            y: Math.round(element.getBoundingClientRect().y),
            width: Math.round(element.getBoundingClientRect().width),
            height: Math.round(element.getBoundingClientRect().height)
          }
        : null;
    return {
      tag: card?.tagName ?? null,
      rows: card?.querySelectorAll('dl > div').length ?? 0,
      card: box(card),
      firstRow: box(first),
      labelFont: first ? getComputedStyle(first.querySelector('dt')).fontSize : null
    };
  });
  console.log(`browser-gate: update card at 1440: ${JSON.stringify(card1440)}`);
  await page.screenshot({ path: path.join(OUT, 'machine-1440.png') });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(300));
  const machine390 = await page.evaluate(() => ({
    viewport: document.documentElement.clientWidth,
    scrollWidth: document.documentElement.scrollWidth,
    rows: document.querySelectorAll('.system-update dl > div').length,
    firstLabel: document.querySelector('.system-update dl > div dt')?.textContent?.trim() ?? ''
  }));
  if (machine390.scrollWidth > machine390.viewport) {
    throw new Error(
      `the Machine tab at 390 scrolls sideways: ${machine390.viewport}/${machine390.scrollWidth}`
    );
  }
  if (machine390.rows !== updateRows.length) {
    throw new Error(
      `the update card drew ${machine390.rows} rows at 390; the fixture has ${updateRows.length}`
    );
  }
  if (machine390.firstLabel !== 'Running') {
    throw new Error(`the update card's first row at 390 was ${JSON.stringify(machine390.firstLabel)}`);
  }
  // The Device tab strip is the workspace's main navigation: its tabs are pinned at 44 high.
  await assertTouchTargets('main', 'Phone Device page', { strict: ['.device-tab'] });

  // **AT 390 THE STRIP SHOWS THE TAB THE ROUTE CHOSE, AND THE CONNECT SHEET FITS (audit-41 F2/F3).**
  // The seven labels are 447 px inside a 358 px strip, and `#device/machine` used to draw no
  // selected tab at all: `Machine` sat at 389..461 with `scrollLeft 0`. The same 390 sheet put 440
  // px of content in a 389 px body — the `Tokens` tab cut to `Toke` and the endpoint sentence cut
  // mid-word. Both are measured as a person meets them: the strip after the viewport resized, the
  // strip on a fresh `#device/machine` load, and the sheet opened from that page's own door.
  const stripFacts = () =>
    page.evaluate(() => {
      const strip = document.querySelector('.device-layout .device-nav');
      const active = strip?.querySelector('[aria-current="page"]');
      const band = strip?.getBoundingClientRect();
      const tab = active?.getBoundingClientRect();
      const style = strip ? getComputedStyle(strip) : null;
      const tabs = [...(strip?.querySelectorAll('.device-tab') ?? [])].map((element) => {
        const rect = element.getBoundingClientRect();
        return {
          label: element.textContent?.trim() ?? '',
          left: Math.round(rect.left),
          right: Math.round(rect.right),
          top: Math.round(rect.top),
          bottom: Math.round(rect.bottom),
          width: Math.round(rect.width),
          height: Math.round(rect.height)
        };
      });
      return {
        viewport: document.documentElement.clientWidth,
        pageWidth: document.documentElement.scrollWidth,
        band: band
          ? {
              left: Math.round(band.left),
              right: Math.round(band.right),
              top: Math.round(band.top),
              bottom: Math.round(band.bottom)
            }
          : null,
        clientWidth: strip?.clientWidth ?? 0,
        scrollWidth: strip?.scrollWidth ?? 0,
        scrollLeft: Math.round(strip?.scrollLeft ?? 0),
        overflowX: style?.overflowX ?? null,
        flexWrap: style?.flexWrap ?? null,
        active: active?.textContent?.trim() ?? null,
        tab: tab ? { left: Math.round(tab.left), right: Math.round(tab.right) } : null,
        tabs,
        rows: new Set(tabs.map((entry) => entry.top)).size
      };
    });
  const stripResized = await stripFacts();
  // The audit's own page: a fresh load at 390 with `#device/machine` in the fragment. The selection
  // is in localStorage, so the route and the machine survive the reload.
  await page.goto(base + '/#device/machine', { waitUntil: 'domcontentloaded', timeout: waitBudget(30_000) });
  await page
    .getByRole('heading', { name: 'Machine operations', exact: true, level: 2 })
    .waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  await page.locator('.device-layout .device-nav').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  await page.locator('.system-update').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  // R4: wait for the route's own state — the Machine tab selected — and for any finite animation
  // to settle, instead of sleeping 400 ms before measuring the strip. A wrong tab still fails the
  // assertion below with exactly what it read.
  await page
    .locator('.device-layout .device-nav [aria-current="page"]')
    .filter({ hasText: 'Machine' })
    .waitFor({ state: 'visible', timeout: waitBudget(10_000) })
    .catch(() => {});
  await waitForAnimationsSettled();
  const stripLoaded = await stripFacts();
  await page.locator('.device-connect button').click();
  const connectPhone = page.getByRole('dialog', { name: 'Connect a client' });
  await connectPhone.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  // The sheet opens on the credential half (the first-connect task); the endpoint layout this
  // block measures is the Endpoint tab's, so open it explicitly.
  await connectPhone.getByRole('tab', { name: 'Endpoint', exact: true }).click();
  // R4: the sheet's 180 ms entrance is an animation; wait for it to finish before measuring the
  // sheet's geometry instead of sleeping 300 ms.
  await waitForAnimationsSettled({ root: '.sheet' });
  const sheetFacts = await page.evaluate(() => {
    const box = (element) => {
      const rect = element?.getBoundingClientRect();
      return rect
        ? {
            left: Math.round(rect.left),
            right: Math.round(rect.right),
            width: Math.round(rect.width),
            height: Math.round(rect.height)
          }
        : null;
    };
    const sheet = document.querySelector('.sheet');
    const body = document.querySelector('.sheet-body');
    const strip = document.querySelector('.connect-sheet .connect-tabs');
    const tabs = [...document.querySelectorAll('.connect-sheet .connect-tabs button')];
    const panel = document.querySelector('.connect-sheet [role="tabpanel"]');
    const doors = document.querySelectorAll('.connect-sheet [role="tabpanel"][id$="-panel-endpoint"] > p.connect-door');
    const door = doors.length === 1 && (doors[0].textContent ?? '').includes('takes a machine token')
      ? doors[0]
      : null;
    return {
      viewport: document.documentElement.clientWidth,
      sheet: box(sheet),
      body: body
        ? { ...box(body), clientWidth: body.clientWidth, scrollWidth: body.scrollWidth }
        : null,
      tabs: tabs.map((tab) => ({ label: tab.textContent?.trim() ?? '', ...box(tab) })),
      tabStrip: box(strip),
      panel: box(panel),
      door: door
        ? { ...box(door), clientWidth: door.clientWidth, scrollWidth: door.scrollWidth }
        : null
    };
  });
  await page.keyboard.press('Escape');
  await connectPhone.waitFor({ state: 'hidden', timeout: waitBudget(5_000) });
  // R4: let any finite transition from closing the sheet settle instead of sleeping 200 ms.
  await waitForAnimationsSettled();

  const phoneProblems = [];
  for (const [where, facts] of [
    ['after the resize', stripResized],
    ['on a fresh #device/machine load', stripLoaded]
  ]) {
    if (facts.active !== 'Machine') {
      phoneProblems.push(`${where} the strip's active tab read ${JSON.stringify(facts.active)}`);
    }
    if (!facts.band || !facts.tab) {
      phoneProblems.push(`${where} the strip or its active tab has no box`);
    } else if (facts.tab.left < facts.band.left - 1 || facts.tab.right > facts.band.right + 1) {
      phoneProblems.push(
        `${where} Machine sits at ${facts.tab.left}..${facts.tab.right}, outside the strip ` +
          `${facts.band.left}..${facts.band.right} (scrollLeft ${facts.scrollLeft})`
      );
    }
    if (facts.pageWidth > facts.viewport) {
      phoneProblems.push(`${where} the Device page scrolls sideways (${facts.viewport}/${facts.pageWidth})`);
    }
    // ux-audit-console.md:21 (P0): Tools/Memory/Machine were hidden behind a hidden scrollbar at
    // 390. The approved fix wraps ALL eight destinations into rows, so the strict check is that
    // every tab is labelled, boxed, unclipped, wrapped and reachable — not that the strip scrolls.
    const wanted = ['Terminal', 'Screen', 'Files', 'Runs', 'Tools', 'Machine'];
    const labels = facts.tabs.map((entry) => entry.label);
    if (labels.join('|') !== wanted.join('|')) {
      phoneProblems.push(`${where} the strip's tabs read ${JSON.stringify(labels)}`);
    }
    if (facts.tabs.length > 6) {
      phoneProblems.push(`${where} the Device strip has ${facts.tabs.length} tabs (max 6)`);
    }
    if (facts.tabs.some((entry) => ['Overview', 'Memory'].includes(entry.label))) {
      phoneProblems.push(
        `${where} a retired destination is still a tab: ${JSON.stringify(labels)}`
      );
    }
    for (const entry of facts.tabs) {
      if (entry.width <= 0 || entry.height <= 0) {
        phoneProblems.push(`${where} ${entry.label} has no visible box`);
      }
      if (!facts.band || entry.left < facts.band.left - 1 || entry.right > facts.band.right + 1) {
        phoneProblems.push(
          `${where} ${entry.label} is clipped horizontally at ${entry.left}..${entry.right} ` +
            `in ${facts.band?.left}..${facts.band?.right}`
        );
      }
      if (!facts.band || entry.top < facts.band.top - 1 || entry.bottom > facts.band.bottom + 1) {
        phoneProblems.push(
          `${where} ${entry.label} is clipped vertically at ${entry.top}..${entry.bottom} ` +
            `in ${facts.band?.top}..${facts.band?.bottom}`
        );
      }
    }
    if (facts.rows < 2) {
      phoneProblems.push(`${where} the tabs did not wrap into rows (${facts.rows} row(s))`);
    }
    if (
      facts.scrollWidth > facts.clientWidth + 1 ||
      facts.scrollLeft !== 0 ||
      facts.overflowX !== 'visible' ||
      facts.flexWrap !== 'wrap'
    ) {
      phoneProblems.push(
        `${where} the strip hides tabs behind horizontal overflow ` +
          `(${facts.clientWidth}/${facts.scrollWidth}, scrollLeft ${facts.scrollLeft}, ` +
          `overflow-x ${facts.overflowX}, flex-wrap ${facts.flexWrap})`
      );
    }
  }
  if (!sheetFacts.sheet || !sheetFacts.body) {
    phoneProblems.push('the 390 Connect sheet or its body has no box');
  } else {
    if (Math.abs(sheetFacts.sheet.width - sheetFacts.viewport) > 1) {
      phoneProblems.push(
        `the 390 sheet is ${sheetFacts.sheet.width} px wide in a ${sheetFacts.viewport} px viewport`
      );
    }
    if (sheetFacts.body.scrollWidth > sheetFacts.body.clientWidth + 1) {
      phoneProblems.push(
        `the sheet body scrolls sideways (` +
          `${sheetFacts.body.clientWidth}/${sheetFacts.body.scrollWidth})`
      );
    }
    const inner = { left: sheetFacts.body.left, right: sheetFacts.body.right };
    const insideBody = (element) =>
      element && element.left >= inner.left - 1 && element.right <= inner.right + 1;
    if (!insideBody(sheetFacts.tabStrip)) {
      phoneProblems.push(
        `the sheet's tab strip is outside the body: ${JSON.stringify(sheetFacts.tabStrip)}`
      );
    }
    if (sheetFacts.tabs.map((tab) => tab.label).join(' · ') !== 'Endpoint · Clients and tokens') {
      phoneProblems.push(
        `the sheet's tabs read ${JSON.stringify(sheetFacts.tabs.map((tab) => tab.label))}`
      );
    }
    for (const tab of sheetFacts.tabs) {
      if (!insideBody(tab)) {
        phoneProblems.push(
          `the ${tab.label} tab is outside the body (${tab.left}..${tab.right} of ` +
            `${inner.left}..${inner.right})`
        );
      }
    }
    if (!insideBody(sheetFacts.panel)) {
      phoneProblems.push(`the Endpoint panel is outside the body: ${JSON.stringify(sheetFacts.panel)}`);
    }
    if (!sheetFacts.door) {
      phoneProblems.push('the endpoint sentence is missing from the 390 sheet');
    } else {
      if (!insideBody(sheetFacts.door)) {
        phoneProblems.push(
          `the endpoint sentence is outside the body (${sheetFacts.door.left}..${sheetFacts.door.right})`
        );
      }
      if (sheetFacts.door.scrollWidth > sheetFacts.door.clientWidth + 1) {
        phoneProblems.push(
          `the endpoint sentence is ${sheetFacts.door.scrollWidth} px in a ` +
            `${sheetFacts.door.clientWidth} px column`
        );
      }
      if (sheetFacts.door.height < 24) {
        phoneProblems.push(
          `the endpoint sentence is one ${sheetFacts.door.height} px line in a 358 px column`
        );
      }
    }
  }
  if (phoneProblems.length > 0) {
    throw new Error(`the 390 Device strip / Connect sheet: ${phoneProblems.join('; ')}`);
  }
  console.log(
    `browser-gate: at 390 #device/machine's strip is ${stripLoaded.clientWidth}/` +
      `${stripLoaded.scrollWidth}, scrollLeft ${stripLoaded.scrollLeft}, ${stripLoaded.rows} rows, ` +
      `overflow-x ${stripLoaded.overflowX}, flex-wrap ${stripLoaded.flexWrap}, tabs ` +
      `${stripLoaded.tabs.map((entry) => entry.label).join(' · ')}; active ` +
      `${JSON.stringify(stripLoaded.active)} at ${stripLoaded.tab.left}..${stripLoaded.tab.right} ` +
      `in ${stripLoaded.band.left}..${stripLoaded.band.right}; the Connect sheet is ` +
      `${sheetFacts.sheet.width} px with a ${sheetFacts.body.clientWidth}/` +
      `${sheetFacts.body.scrollWidth} body and a ${sheetFacts.door.clientWidth}/` +
      `${sheetFacts.door.scrollWidth} endpoint sentence`
  );
  await page.screenshot({ path: path.join(OUT, 'machine-390.png') });
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(200));
  step(
    `the update card keeps its ${machine390.rows} labelled rows at 390 with no sideways scroll ` +
      `(${machine390.viewport}/${machine390.scrollWidth})`
  );

  // **A RETIRED TAB NAME IS A BOOKMARK, NOT A DEAD LINK.** Overview and Memory are no longer
  // destinations: their questions belong to Machine and to the memory section inside Tools. The
  // addresses still resolve, and the writer normalizes them, so the bar settles on the real one.
  // The writer normalizes the address in an effect, so wait for the canonical fragment instead
  // of racing the paint that showed the page.
  const settlesOn = async (wanted) => {
    try {
      // A Device address carries the selected machine as `?machine=`; the tab is the position.
      await page.waitForFunction((expected) => location.hash.split('?')[0] === expected, wanted, { timeout: waitBudget(10_000) });
    } catch {
      const hash = await page.evaluate(() => location.hash);
      throw new Error(`the retired address did not normalize to ${wanted}: ${JSON.stringify(hash)}`);
    }
  };
  // Arrive from another destination: a fragment that changes no state cannot be rewritten by
  // the writer effect (it only runs when the surface changed), so the bookmark is opened from
  // Home, the way a person who is elsewhere clicks it.
  await page.goto(base + '/#home', { waitUntil: 'domcontentloaded', timeout: waitBudget(30_000) });
  await page.goto(base + '/#device/overview', { waitUntil: 'domcontentloaded', timeout: waitBudget(30_000) });
  await page.getByRole('heading', { name: 'Machine operations', exact: true, level: 2 }).waitFor({ timeout: waitBudget(10_000) });
  await settlesOn('#device/machine');
  await page.goto(base + '/#device/memory', { waitUntil: 'domcontentloaded', timeout: waitBudget(30_000) });
  await page.getByRole('heading', { name: 'Tools', exact: true, level: 2 }).waitFor({ timeout: waitBudget(10_000) });
  await page.locator('#tools-memory').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  await settlesOn('#device/tools');
  step("retired Device addresses still land: overview -> Machine, memory -> Tools' memory section");

  // **THE SCREEN PAGE NAMES THE HELPER'S SESSION BEFORE THE PRESS (audit 37 F3).** The fleet's
  // helper fact is session 2 and session 2 is disconnected; the measured live page offered the
  // button and answered the device's `os error 5`. The control now carries the fact and the way
  // out, disabled: a press the page already knows the answer to is not an invitation.
  await page
    .locator('nav.device-tabs')
    .getByRole('button', { name: 'Screen', exact: true })
    .click();
  await page
    .getByRole('heading', { name: 'Screen', exact: true, level: 2 })
    .waitFor({ timeout: waitBudget(10_000) });
  const helperSessionLine = (await page.locator('#screen-helper-session').innerText()).trim();
  for (const fact of ['session 2, which is disconnected', 'Sign in at the machine']) {
    if (!helperSessionLine.includes(fact)) {
      throw new Error(
        `the Screen helper line read "${helperSessionLine}", missing ${JSON.stringify(fact)}`
      );
    }
  }
  // **ONE REFUSAL, ONCE (the thirtieth list, item 1).** Measured at 1440 with the helper
  // unregistered: the Screen tab carried 591 characters for one disabled button and told the same
  // refusal three times — the lead's `…locked and disconnected sessions refuse.`, the reason's
  // `Capture is off: …`, and a paragraph above the button ending `… not a black frame.` This leg
  // counts the sentences that name a refusal and fails if a third one comes back.
  const screenSentences = await page.evaluate(() => {
    const screen = document.querySelector('main');
    const notes = [...document.querySelectorAll('.screen-view-note, .screen-capture-reason, .hint')]
      .filter((element) => element.getClientRects().length > 0)
      .map((element) => (element.textContent ?? '').replace(/\s+/g, ' ').trim())
      .filter((text) => text.length > 0);
    const refusals = notes.filter((text) =>
      /locked|disconnected|refus|Capture is off|cannot be captured/i.test(text)
    );
    return { notes: notes.slice(0, 6), refusals, chars: (screen?.innerText ?? '').length };
  });
  if (screenSentences.refusals.length > 1) {
    throw new Error(
      `the Screen tab states the refusal ${screenSentences.refusals.length} times: ${JSON.stringify(
        screenSentences.refusals
      )}`
    );
  }
  step(
    `the Screen tab states its refusal once (${screenSentences.refusals.length} of ${screenSentences.notes.length} notes, page ${screenSentences.chars} chars)`
  );

  const captureButton = page.getByRole('button', { name: 'Capture screen', exact: true });
  if (!(await captureButton.isDisabled())) {
    throw new Error('Capture screen is enabled while the helper\'s session is disconnected');
  }
  if (!((await captureButton.getAttribute('title')) ?? '').includes('session 2')) {
    throw new Error('the disabled Capture screen does not name the helper\'s session');
  }
  step(`the Screen page states "${helperSessionLine}" and disables Capture screen`);
  // r48 AX3 (flag-gated): Capture disabled state as one AX node (disconnected direction).
  if (ax) {
    const { pruned } = await ax.snapshot('ax:screen-capture-disabled', 'screen-capture.ax.jsonl');
    const btns = axFind(pruned, { role: 'button', name: 'Capture screen' });
    if (btns.length !== 1 || btns[0].props.disabled !== true) {
      throw new Error(`ax:screen-capture-disabled expected button 'Capture screen' props.disabled=true, got ${JSON.stringify(btns.map((n) => n.props))}`);
    }
    step('ax:screen-capture-disabled');
  }
  await renderedAcceptance('screen-disconnected-1280', 'screen', 'workspace');
  await page.screenshot({ path: path.join(OUT, '05b-screen-disconnected.png') });

  // **A HELPER THE FLEET SAYS IS NOT REGISTERED IS NOT AN INVITATION.** The session fact above
  // disables the press because the helper is registered in a dead session; this leg removes the
  // registration itself and proves the button is off for that stronger fact too. The fleet read is
  // event-driven now and its fallback is a minute, so the page is asked to look again the way the
  // operator does: the window's own focus event, which the page reads as "the tab is back".
  const registeredHelper = DEVICE.host.helper;
  DEVICE.host.helper = { registered: false, pid: null, session: null };
  try {
    await rereadFleet();
    await page.waitForFunction(
      () => {
        const button = document.querySelector('.screen-capture');
        return (
          document.querySelector('#screen-helper-missing') !== null &&
          button instanceof HTMLButtonElement &&
          button.disabled
        );
      },
      undefined,
      { timeout: waitBudget(15_000) }
    );
    const helperMissing = await page.evaluate(() => {
      const button = document.querySelector('.screen-capture');
      const note = document.querySelector('#screen-helper-missing');
      return {
        disabled: button instanceof HTMLButtonElement ? button.disabled : false,
        title: button?.getAttribute('title') ?? '',
        note: note?.textContent?.trim() ?? ''
      };
    });
    if (!helperMissing.note.includes('has not registered')) {
      throw new Error(
        `the Screen helper-missing line read ${JSON.stringify(helperMissing.note)}`
      );
    }
    if (!helperMissing.title.includes('has not registered')) {
      throw new Error('the disabled Capture screen does not name the unregistered helper');
    }
    await renderedAcceptance('screen-helper-missing-1280', 'screen', 'workspace');
    await page.screenshot({ path: path.join(OUT, '05c-screen-helper-missing.png') });
    step('the Screen page disables Capture screen when the fleet says the helper has not registered');
    // r48 AX3 (flag-gated, helper-missing direction; same leg/file, no extra step).
    if (ax) {
      const { pruned } = await ax.snapshot('ax:screen-capture-disabled', 'screen-capture.ax.jsonl');
      const btns = axFind(pruned, { role: 'button', name: 'Capture screen' });
      if (btns.length !== 1 || btns[0].props.disabled !== true) {
        throw new Error(`ax:screen-capture-disabled (helper missing) expected props.disabled=true, got ${JSON.stringify(btns.map((n) => n.props))}`);
      }
    }
  } finally {
    DEVICE.host.helper = registeredHelper;
  }

  // **THE FILES FILTER STARTS WITH THE LIST ON A PHONE.** The measured 390 page wrapped the filter
  // onto its own line but `margin-left: auto` pushed it to x=101 while New folder and Upload began
  // at x=33. It is a full-width line aligned with the other controls now. The listing comes from
  // the gate's `files.list` stub, so the filter (drawn only with entries) is on the page.
  await page
    .locator('nav.device-tabs')
    .getByRole('button', { name: 'Files', exact: true })
    .click();
  await page.getByRole('heading', { name: 'Files', exact: true, level: 2 }).waitFor({
    timeout: waitBudget(10_000)
  });
  await page.locator('.files-filter input').waitFor({ timeout: waitBudget(10_000) });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(300));
  const files390 = await page.evaluate(() => {
    const tools = document.querySelector('.files-tools');
    const filter = document.querySelector('.files-filter');
    const newFolder = document.querySelector('.files-new');
    const box = (element) => {
      const at = element?.getBoundingClientRect();
      return at ? { left: Math.round(at.left), width: Math.round(at.width) } : null;
    };
    return {
      viewport: document.documentElement.clientWidth,
      scrollWidth: document.documentElement.scrollWidth,
      tools: box(tools),
      filter: box(filter),
      newFolder: box(newFolder)
    };
  });
  console.log(`browser-gate: Files at 390: ${JSON.stringify(files390)}`);
  if (files390.scrollWidth > files390.viewport) {
    throw new Error(
      `the Files page at 390 scrolls sideways: ${files390.viewport}/${files390.scrollWidth}`
    );
  }
  if (!files390.filter || !files390.newFolder || !files390.tools) {
    throw new Error('the Files toolbar, filter or New folder has no box at 390');
  }
  if (files390.filter.left !== files390.newFolder.left) {
    throw new Error(
      `the Files filter starts at x=${files390.filter.left}, not with the other controls at ` +
        `x=${files390.newFolder.left}`
    );
  }
  if (files390.filter.width < files390.tools.width - 2) {
    throw new Error(
      `the Files filter is ${files390.filter.width} px wide in a ${files390.tools.width} px toolbar`
    );
  }
  await page.screenshot({ path: path.join(OUT, '05d-files-390.png') });
  step(
    `at 390 the Files filter starts at x=${files390.filter.left} with the other controls and spans ` +
      `the ${files390.tools.width} px toolbar`
  );

  // **THE MACHINE KEEPS ITS CONNECT DOOR.** The button the audit measured at 1440 (59×28 at the
  // head's right edge) is still the desktop door, named for the sheet it opens. The phone leg below
  // measures the same button at 390, where the old rule removed it.
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(300));
  const deviceConnect1440 = await page.evaluate(() => {
    const host = document.querySelector('.device-connect');
    const button = host?.querySelector('button');
    const box = button?.getBoundingClientRect();
    return {
      viewport: document.documentElement.clientWidth,
      scrollWidth: document.documentElement.scrollWidth,
      display: host ? getComputedStyle(host).display : null,
      visible: button != null && button.offsetParent !== null,
      width: Math.round(box?.width ?? 0),
      height: Math.round(box?.height ?? 0),
      right: Math.round(box?.right ?? 0)
    };
  });
  console.log(`browser-gate: device connect at 1440: ${JSON.stringify(deviceConnect1440)}`);
  if (!deviceConnect1440.visible || deviceConnect1440.display === 'none') {
    throw new Error('the Device head has no visible Connect button at 1440');
  }
  if (deviceConnect1440.width < 50 || deviceConnect1440.height < 32) {
    throw new Error(
      `the 1440 Connect button is ${deviceConnect1440.width}×${deviceConnect1440.height}, ` +
        'below the A3 32 px desktop minimum control height'
    );
  }
  if (
    deviceConnect1440.right > deviceConnect1440.viewport ||
    deviceConnect1440.scrollWidth > deviceConnect1440.viewport
  ) {
    throw new Error('the 1440 Device head does not fit its viewport');
  }
  step(
    `at 1440 the Device head keeps its ${deviceConnect1440.width}×${deviceConnect1440.height} ` +
      `Connect button (right ${deviceConnect1440.right} px) named "Connect a client"`
  );
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.waitForTimeout(waitBudget(300));

  // THE SHEET MINTS; ACCESS OWNS THE REGISTRY. The Connect sheet has no token list to check;
  // `GET /tokens` is the Access destination's, so the list leg runs there after the sheet's.
  await page.getByRole('button', { name: 'Connect a client', exact: true }).click();
  const connect = page.getByRole('dialog', { name: 'Connect a client' });
  await connect.waitFor({ timeout: waitBudget(10_000) });
  await connect.getByRole('tab', { name: 'Clients and tokens' }).click();
  if (await connect.locator('.token-table').count()) {
    throw new Error("the Connect sheet drew the token registry; the registry is Access's");
  }

  // **THE MACHINE FORM COUNTS THE STATIC CATALOGUE.** The registry's eight tools carry two
  // destructive flags on the gate machine; the sentence under them must state that count, not a blank.
  const machineCount = connect.getByText('8 tools · 2 can change this machine', { exact: true });
  await machineCount.waitFor({ timeout: waitBudget(10_000) });
  step(`the machine token form counts the static catalogue: "${(await machineCount.innerText()).trim()}"`);
  await page.keyboard.press('Escape');
  await connect.waitFor({ state: 'detached' });

  // THE CREDENTIAL LIST IS THE WHOLE REGISTRY, AND IT IS THE ACCESS PAGE'S. `GET /tokens` is the
  // only list route; a row for another machine is still a real token and hidden rows made an
  // occupied registry read "none".
  await page.evaluate(() => { location.hash = '#access'; });
  await page.locator('main[data-ui-surface="access"]').waitFor({ timeout: waitBudget(10_000) });
  const access = page.locator('.access-page');
  const tokenRows = access.locator('.token-table tbody tr');
  await tokenRows.first().waitFor({ timeout: waitBudget(10_000) });
  const drawn = await tokenRows.count();
  if (drawn !== TOKENS.length) {
    throw new Error(`the token list drew ${drawn} rows for ${TOKENS.length} registry tokens`);
  }
  const listed = await access.locator('.token-table tbody').innerText();
  for (const token of TOKENS) {
    if (!listed.includes(token.name)) throw new Error(`the token list dropped ${token.name}`);
  }
  step("opened Access; one row per registry token, including another machine's");

  // **THE TOKEN SHEET'S DATES ARE THE CONSOLE'S, NOT THE BROWSER'S.** The cells used
  // `toLocaleDateString()`, so an en-US browser read `11/4/2026` and no other locale could be sure
  // of the order. They are ISO now (the audit's own shape), the exact moment is in the cell's
  // title, and a token minted without a lifetime still reads `never`.
  const isoDay = (ms) => {
    const at = new Date(ms);
    const pad = (value) => String(value).padStart(2, '0');
    return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
  };
  const exactMoment = (ms) => {
    const at = new Date(ms);
    const pad = (value) => String(value).padStart(2, '0');
    return (
      `${isoDay(ms)} ${pad(at.getHours())}:${pad(at.getMinutes())}:${pad(at.getSeconds())}` +
      ` (${at.toISOString()})`
    );
  };
  // **THE DATES ARE THE RECORD'S NOW (the twenty-sixth list, item 3).** A summary row states only
  // what differs between credentials (how many machines, when it was last used); the id, the tool
  // count and the three dates are one press away, in the record that button opens. The gate opens
  // the first token's record and reads those cells there, so the ISO shape and the exact moment in
  // the `title` are still measured, on the surface that now carries them.
  const dated = tokenRows.first();
  const datedFace = await dated.innerText();
  if (!datedFace.includes('used ') && !datedFace.includes('never used')) {
    throw new Error(`the first token's row states no use: ${JSON.stringify(datedFace)}`);
  }
  await dated.getByRole('button', { name: /^[^]*Show details/ }).or(
    dated.locator('.token-disclosure')
  ).first().click();
  const datedRecord = page.locator('.token-record').first();
  await datedRecord.waitFor({ timeout: waitBudget(10_000) });
  const recordField = (label) => datedRecord.locator('dt', { hasText: label }).locator('..').locator('dd');
  const createdCell = datedRecord.locator('dt:text-is("Created") + dd time');
  const usedCell = datedRecord.locator('dt:text-is("Last used") + dd time');
  const expiresCell = datedRecord.locator('dt:text-is("Expires") + dd time');
  for (const [cell, atMs, label] of [
    [createdCell, TOKENS[0].created_at_ms, 'created'],
    [usedCell, TOKENS[0].last_used_ms, 'used'],
    [expiresCell, TOKENS[0].expires_at_ms, 'expires']
  ]) {
    const day = await cell.innerText();
    if (day !== isoDay(atMs)) {
      throw new Error(`the token's ${label} date reads "${day}", not ${isoDay(atMs)}`);
    }
    const title = await cell.getAttribute('title');
    if (title !== exactMoment(atMs)) {
      throw new Error(`the token's ${label} title reads "${title}", not the exact moment`);
    }
  }
  // Every absolute date the sheet states is the audit's shape; a locale's slash form fails here.
  for (const day of await access.locator('.token-table time').allInnerTexts()) {
    if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) {
      throw new Error(`the token sheet drew a non-ISO date: "${day}"`);
    }
  }
  // A token with neither a use nor a lifetime keeps the words; no element pretends to a date.
  const neverToken = tokenRows.filter({ hasText: 'zss-harness-20261106-fleet' });
  await neverToken.locator('.token-disclosure').click();
  const neverRecord = page.locator('.token-record').first();
  const neverExpiry = (await neverRecord.locator('dt:text-is("Expires") + dd').innerText()).trim();
  // At the sheet's 600 px container width the cell's own `Expires` label is inline, so the value is
  // the cell's suffix; a digit anywhere would mean a date was drawn for a token that has none.
  if (neverExpiry !== 'never' || /\d/.test(neverExpiry)) {
    throw new Error(`a token with no expiry read ${JSON.stringify(neverExpiry)}, not never`);
  }
  if ((await neverToken.locator('.token-expires time').count()) !== 0) {
    throw new Error('a token with no expiry drew a date');
  }
  // The row says `never used` in its own words, and the record says `never` for the date.
  const neverUsed = await neverToken.locator('.token-facts').innerText();
  if (!neverUsed.includes('never used') || neverUsed.includes('used 2')) {
    throw new Error(`a token that was never used read ${JSON.stringify(neverUsed)}, not never used`);
  }
  const neverRecordUsed = (await neverRecord.locator('dt:text-is("Last used") + dd').innerText()).trim();
  if (neverRecordUsed !== 'never') {
    throw new Error(`a token that was never used drew ${JSON.stringify(neverRecordUsed)} for its date`);
  }
  step(
    'the token sheet dates created/used/expires in ISO with the exact moment in the title, and never for a token with no expiry'
  );
  await page.screenshot({ path: path.join(OUT, '06-connect-tokens.png') });

  // ITEM 5, MEASURED AT 1280. The token row is measured against its own scroller: the old sixth
  // column put Revoke past the sheet's right edge when the registry lived in a 600 px sheet.
  await page.waitForTimeout(waitBudget(400));
  const scroller1280 = await access.locator('.token-table-scroll').boundingBox();
  // **ONE LINE, NOT 156 PX (the twenty-sixth list, item 3).** Measured before this change on the
  // operator's page: seven rows of 156-164 px each repeating `39 tools · destructive allowed ·
  // Expires never`. A summary row now states the two facts that differ, so the gate records its
  // height beside the sheet's — a regression that puts the table cells back shows up as a number.
  const rowGeometry = await page.locator('.token-table tbody tr.token-row').evaluateAll((rows) =>
    rows.map((row) => Math.round(row.getBoundingClientRect().height))
  );
  step(`token rows at 1280 measure ${JSON.stringify(rowGeometry)} px tall (was 156-164 before item 3)`);
  const revoke1280 = await tokenRows.first().getByRole('button', { name: 'Revoke' }).boundingBox();
  if (!scroller1280 || !revoke1280) throw new Error('the token list or its Revoke has no box');
  const inside = (box, outer) =>
    box.x >= outer.x - 0.5 && box.x + box.width <= outer.x + outer.width + 0.5;
  console.log(
    `browser-gate: tokens at 1280: list x ${Math.round(scroller1280.x)}..${Math.round(
      scroller1280.x + scroller1280.width
    )}, Revoke x ${Math.round(revoke1280.x)}..${Math.round(revoke1280.x + revoke1280.width)}`
  );
  if (!inside(revoke1280, scroller1280)) {
    throw new Error("the first token's Revoke is outside the token list at 1280");
  }

  // THE PHONE HALF. Resize the same page: the audit table must drop its sixth column, put the
  // disclosure in the first cell, and fit the 390 px content without a sideways scroll.
  // The phone half measures the Device shell, so go back to the machine destination first.
  await page.evaluate(() => { location.hash = '#device/machine'; });
  await page.locator('main[data-ui-surface="machine"]').waitFor({ timeout: waitBudget(10_000) });
  await page.waitForTimeout(waitBudget(250));
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(400));
  // **THE PHONE KEEPS THE BUILD.** The topbar used to hide its whole meta span below 640 px, so an
  // offline Device page at 390 named its version nowhere (the 14R's `v0.3.275` existed only on
  // Home). The version has its own element now; the status word is what the phone drops.
  const topbarBuild390 = await page.evaluate(() => {
    const version = document.querySelector('.machine-menu-version');
    const label = document.querySelector('.machine-menu-label');
    const box = version?.getBoundingClientRect();
    const labelBox = label?.getBoundingClientRect();
    return {
      label: label?.textContent?.trim() ?? null,
      labelWidth: Math.round((labelBox?.width ?? 0) * 100) / 100,
      text: version?.textContent?.trim() ?? null,
      visible: version !== null && version.getClientRects().length > 0,
      width: Math.round((box?.width ?? 0) * 100) / 100,
      right: Math.round(box?.right ?? 0),
      viewport: document.documentElement.clientWidth
    };
  });
  if (!topbarBuild390.visible || !/^· v\d/.test(topbarBuild390.text ?? '')) {
    throw new Error(`the 390 topbar's build reads ${JSON.stringify(topbarBuild390)}`);
  }
  if (topbarBuild390.right > topbarBuild390.viewport) {
    throw new Error(`the 390 topbar's build is outside the viewport: ${topbarBuild390.right}`);
  }
  // A zero-width label or build passes both checks above; it must not pass these.
  if (!(topbarBuild390.labelWidth > 0)) {
    throw new Error(`the 390 topbar's machine label is zero-width: ${JSON.stringify(topbarBuild390)}`);
  }
  if (!(topbarBuild390.width > 0)) {
    throw new Error(`the 390 topbar's build is zero-width: ${JSON.stringify(topbarBuild390)}`);
  }
  step(
    `at 390 the topbar keeps the machine (${topbarBuild390.label}, ${topbarBuild390.labelWidth} px) ` +
      `and the build (${topbarBuild390.text}, ${topbarBuild390.width} px) beside it, as 1440 does`
  );
  // **THE PHONE KEEPS THE MACHINE'S CONNECT DOOR (audit 25 F6).** At 390 the old rule removed the
  // button outright (`display: none`, `offsetParent === null`). The same button now sits on the
  // title's row, named "Connect a client"; its click opens the same sheet on this machine, the tab
  // bar keeps its own row below, and the page does not scroll sideways.
  const deviceConnect390 = page.getByRole('button', { name: 'Connect a client', exact: true });
  const connectBox390 = await deviceConnect390.boundingBox();
  const connectFacts390 = await page.evaluate(() => {
    const host = document.querySelector('.device-connect');
    const button = host?.querySelector('button');
    const box = button?.getBoundingClientRect();
    const h1 = document.querySelector('.device-heading h1')?.getBoundingClientRect();
    const tabs = document.querySelector('.device-layout .device-nav')?.getBoundingClientRect();
    return {
      viewport: document.documentElement.clientWidth,
      scrollWidth: document.documentElement.scrollWidth,
      display: host ? getComputedStyle(host).display : null,
      offsetParent: button ? button.offsetParent !== null : false,
      width: Math.round(box?.width ?? 0),
      height: Math.round(box?.height ?? 0),
      right: Math.round(box?.right ?? 0),
      titleTop: Math.round(h1?.top ?? 0),
      buttonTop: Math.round(box?.top ?? 0),
      tabsTop: Math.round(tabs?.top ?? 0)
    };
  });
  console.log(`browser-gate: device connect at 390: ${JSON.stringify(connectFacts390)}`);
  if (!connectBox390 || !connectFacts390.offsetParent || connectFacts390.display === 'none') {
    throw new Error('the 390 Device head still hides its Connect button');
  }
  if (connectFacts390.right > connectFacts390.viewport) {
    throw new Error(`the 390 Connect button is outside the viewport at ${connectFacts390.right} px`);
  }
  if (connectFacts390.scrollWidth > connectFacts390.viewport) {
    throw new Error(
      `the Device page scrolls sideways at 390: ${connectFacts390.scrollWidth} > ` +
        `${connectFacts390.viewport}`
    );
  }
  if (connectFacts390.tabsTop <= connectFacts390.buttonTop) {
    throw new Error('the 390 Connect button does not sit on the title row above the tab bar');
  }
  await page.screenshot({ path: path.join(OUT, '06d-device-connect-390.png') });
  await deviceConnect390.click();
  const connect390 = page.getByRole('dialog', { name: 'Connect a client' });
  await connect390.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  // The sheet opens on credentials; the endpoint address is the Endpoint tab's.
  await connect390.getByRole('tab', { name: 'Endpoint', exact: true }).click();
  const endpoint390 = (await connect390.locator('.endpoint').innerText()).trim();
  if (endpoint390 !== `${base}/mcp/${DEVICE.id}`) {
    throw new Error(
      `the 390 Connect sheet opened ${JSON.stringify(endpoint390)}, not this machine's endpoint`
    );
  }
  // R4: the sheet's entrance is an animation; let it settle before the evidence screenshot.
  await waitForAnimationsSettled({ root: '.sheet' });
  await page.screenshot({ path: path.join(OUT, '06e-device-connect-sheet-390.png') });
  await page.locator('.sheet-close').first().click();
  await connect390.waitFor({ state: 'hidden', timeout: waitBudget(5_000) });
  if (!(await deviceConnect390.evaluate((button) => button === document.activeElement))) {
    throw new Error('the 390 Connect sheet did not return focus to its button');
  }
  step(
    `at 390 the Device head keeps a ${connectFacts390.width}×${connectFacts390.height} Connect ` +
      `button (right ${connectFacts390.right} px); its click opens this machine's Connect sheet`
  );
  // The same sentence at 390: the status, version and start stack inside one card, and the silence's
  // age is still stated. The fleet list is Home with no machine chosen, so clear the choice through
  // the header's own menu first. While it is open, the menu proves it is a switcher: name, state and
  // build only, never Home's board (disk, the day's calls, the last absence).
  await page.locator('details.machine-menu > summary').click();
  const switcherRows = await page.evaluate(() =>
    [...document.querySelectorAll('.machine-pop > button')]
      .filter((button) => button.querySelector('.machine-pop-name'))
      .map((button) => button.textContent?.trim() ?? '')
  );
  if (switcherRows.length === 0) {
    throw new Error('the machine menu drew no machine row');
  }
  for (const row of switcherRows) {
    if (/GiB|client calls?|\bfailed\b|back |away since/.test(row)) {
      throw new Error(`the machine menu drew a board fact: "${row}"`);
    }
    if (!/(online|offline) · v\d/.test(row)) {
      throw new Error(`the machine menu row lost its state and build: "${row}"`);
    }
  }
  step(`the machine menu is a switcher (${switcherRows.length} rows: name, state, build; no counters)`);
  await page.getByRole('button', { name: 'All machines' }).click();
  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  await page.waitForFunction(() => document.querySelectorAll('.attention-row').length === 4, null, { timeout: waitBudget(10_000) });
  const attention390 = await page.evaluate(() => {
    const attention = document.querySelector('.attention');
    return { attentionRows: attention?.querySelectorAll('.attention-row').length ?? 0,
      attentionNames: [...(attention?.querySelectorAll('.attention-machine') ?? [])].map((node) => node.textContent.trim()),
      attentionDoors: [...(attention?.querySelectorAll('.attention-row') ?? [])].map((node) => node.querySelectorAll('button').length),
      attentionTop: attention?.getBoundingClientRect().top ?? null };
  });
  await clickWorkspace('Machines');
  await page.getByRole('heading', { name: 'Machines', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  await page.getByRole('button', { name: /^Open DESKTOP-14RJCR8/ }).waitFor({ timeout: waitBudget(10_000) });
  const offlineState390 = (
    await page
      .locator('tr.fleet-row', {
        has: page.getByRole('button', { name: /^Open DESKTOP-14RJCR8/ })
      })
      .locator('.fleet-state')
      .textContent()
  )?.trim();
  if (offlineState390 !== 'offline · last seen 1h 49m ago') {
    throw new Error(`the offline row read "${offlineState390}" at 390`);
  }
  step(`at 390 the offline row says "${offlineState390}"`);
  // **AT 390 THE TABLE IS ONE CARD PER MACHINE.** The name owns the first line, status and version
  // share the next, and the start gets the line under them. No sideways scroll, and every fact the
  // desktop table states is still on the card.
  const fleet390 = await page.evaluate(() => {
    const table = document.querySelector('table.fleet-table');
    const rows = [...document.querySelectorAll('tr.fleet-row')].map((row) => {
      const name = row.querySelector('.fleet-name');
      const status = row.querySelector('.fleet-status');
      const version = row.querySelector('.fleet-version');
      const started = row.querySelector('.fleet-started');
      const nameBox = name?.getBoundingClientRect();
      return {
        name: name?.textContent?.trim() ?? '',
        status: status?.textContent?.trim() ?? '',
        version: version?.textContent?.trim() ?? '',
        started: started?.textContent?.trim() ?? '',
        width: Math.round(row.getBoundingClientRect().width),
        height: Math.round(row.getBoundingClientRect().height),
        nameWidth: nameBox ? Math.round(nameBox.width) : 0,
        nameBottom: nameBox ? Math.round(nameBox.bottom) : null,
        statusTop: status ? Math.round(status.getBoundingClientRect().top) : null,
        versionTop: version ? Math.round(version.getBoundingClientRect().top) : null,
        startedTop: started ? Math.round(started.getBoundingClientRect().top) : null
      };
    });
    const attention = document.querySelector('.attention');
    const tableBox = table?.getBoundingClientRect();
    return {
      viewport: window.innerWidth,
      scrollWidth: document.documentElement.scrollWidth,
      rows,
      attentionRows: attention ? attention.querySelectorAll('.attention-row').length : 0,
      attentionNames: attention
        ? [...attention.querySelectorAll('.attention-machine')].map((name) =>
            name.textContent?.trim() ?? ''
          )
        : [],
      attentionDoors: attention
        ? [...attention.querySelectorAll('.attention-row')].map(
            (row) => row.querySelectorAll('button').length
          )
        : [],
      attentionTop: attention ? Math.round(attention.getBoundingClientRect().top) : null,
      tableTop: tableBox ? Math.round(tableBox.top) : null,
      tableBottom: tableBox ? Math.round(tableBox.bottom) : null
    };
  });
  Object.assign(fleet390, attention390); // Attention and inventory are intentionally different A3 pages.
  if (fleet390.rows.length !== 4) {
    throw new Error(`the fleet drew ${fleet390.rows.length} rows at 390`);
  }
  for (const row of fleet390.rows) {
    if (!row.status.includes('online') && !row.status.includes('offline')) {
      throw new Error(`the ${row.name} row lost its status at 390`);
    }
    if (!/^v0\.3\.42$/.test(row.version)) {
      throw new Error(`the ${row.name} row's version read "${row.version}" at 390`);
    }
    if (row.started === '') {
      throw new Error(`the ${row.name} row lost its start at 390`);
    }
    if (row.nameWidth < 120) {
      throw new Error(`the ${row.name} name is only ${row.nameWidth} px wide at 390`);
    }
    if (
      row.statusTop === null ||
      row.versionTop === null ||
      Math.abs(row.statusTop - row.versionTop) > 4
    ) {
      throw new Error(`the ${row.name} row's status and version do not share a line at 390`);
    }
    if (row.startedTop === null || row.nameBottom === null || row.startedTop < row.nameBottom) {
      throw new Error(`the ${row.name} row's start is not below its name at 390`);
    }
    if (row.width > fleet390.viewport) {
      throw new Error(`the ${row.name} card is ${row.width} px wide at 390`);
    }
  }
  // **THE CARD THE GATE JUST MEASURED, AS A PICTURE.** The geometry above is the assertion; this
  // file is so a person can see what those numbers describe without rebuilding the fixture. The
  // fleet sits below the attention block at 390, so the picture starts at the table itself.
  await page.locator('table.fleet-table').scrollIntoViewIfNeeded();
  await page.waitForTimeout(waitBudget(150));
  await page.screenshot({ path: path.join(OUT, '07c-fleet-390.png') });
  // **THE PHONE SHOWS MACHINES, NOT PROBLEMS.** Four machines and five problems are four rows at
  // 390; one door each, so the same machine's action is not offered twice (audit-40 F6).
  if (fleet390.attentionRows !== 4) {
    throw new Error(`the attention block drew ${fleet390.attentionRows} rows at 390, not 4`);
  }
  if (new Set(fleet390.attentionNames).size !== fleet390.attentionNames.length) {
    throw new Error(
      `the attention block drew one machine twice at 390: ${JSON.stringify(fleet390.attentionNames)}`
    );
  }
  if (fleet390.attentionDoors.some((doors) => doors !== 1)) {
    throw new Error(
      `an attention row drew ${JSON.stringify(fleet390.attentionDoors)} doors at 390, not one each`
    );
  }
  if (fleet390.attentionTop === null) throw new Error('Overview has no phone attention context');
  if (fleet390.scrollWidth > fleet390.viewport) {
    throw new Error(
      `the fleet page scrolls sideways at 390: ${fleet390.scrollWidth} > ${fleet390.viewport}`
    );
  }
  const heights390 = fleet390.rows.map((row) => `${row.name} ${row.height}px`).join(', ');
  step(
    `at 390 the fleet is four stacked cards (${heights390}) with a ${fleet390.attentionRows}-row ` +
      'attention block; no sideways scroll'
  );

  // **THE CREDENTIAL HAS A DOOR FROM THE FLEET.** Tokens used to live only under Account → Tokens,
  // so the person adding a machine never met the thing a client needs. The fleet header's secondary
  // control must open the console's one credential sheet on its Tokens section, and the sheet must
  // state the fixed scope before a mint — measured at the phone width the operator's colleague used.
  await page.getByRole('button', { name: 'Tokens', exact: true }).click();
  await page.getByRole('heading', { name: 'Access', level: 1, exact: true }).waitFor({ timeout: waitBudget(10_000) });
  const access390 = page.locator('.access-page');
  // The fleet header's Tokens door is the registry's destination; minting is the page's one verb.
  await access390.getByRole('button', { name: 'Connect a client', exact: true }).click();
  const tokensDoor = page.getByRole('dialog', { name: 'Connect a client' });
  await tokensDoor.waitFor({ timeout: waitBudget(10_000) });
  const tokensDoorTab = tokensDoor.getByRole('tab', { name: 'Clients and tokens', exact: true });
  if ((await tokensDoorTab.getAttribute('aria-selected')) !== 'true') {
    throw new Error("the fleet's Tokens door opened the sheet on another section");
  }
  const fixedScope = tokensDoor.getByText(
    "A token's machine scope is fixed when it is created. Rotate keeps it; to cover different " +
      'machines, create a new token.'
  );
  await fixedScope.waitFor({ state: 'visible', timeout: waitBudget(5_000) });
  // **THE FLEET FORM COUNTS THE REGISTRY, NOT A FALSE ZERO.** No machine is selected here, so the
  // only catalogue is `/tools`: eight tools, two destructive. The measured bug printed
  // `0 can change this machine` over exactly this form while the machine form printed the real count.
  const fleetCount = tokensDoor.getByText(
    '8 tools · 2 can change this machine · one list for every machine in the token\'s scope',
    { exact: true }
  );
  await fleetCount.waitFor({ timeout: waitBudget(10_000) });
  step(`the fleet token form counts the registry: "${(await fleetCount.innerText()).trim()}"`);
  // **THE COVERAGE SENTENCE MARKS THE MACHINES IT WILL COVER.** The fleet row behind this sheet read
  // 14RJCR8's silence as 1h 49m; the sentence a person choosing "all machines" reads must state the
  // same thing about the same machine, or the dead machine looks live. The state is a statement about
  // the scope, not a filter of it: the sentence still names every enrolled machine.
  const coverage = (
    await tokensDoor.getByText(/This token will cover the \d+ machines enrolled now:/).innerText()
  ).trim();
  if (!coverage.includes(`${DEVICE.name} (online)`)) {
    throw new Error(`the coverage sentence did not mark the live machine: ${JSON.stringify(coverage)}`);
  }
  const markedOffline = `${OFFLINE_DEVICE.name} (${offlineState390.replace(' · ', ', ')})`;
  if (!coverage.includes(markedOffline)) {
    throw new Error(
      `the coverage sentence did not mark the silent machine as ${JSON.stringify(markedOffline)}: ` +
        JSON.stringify(coverage)
    );
  }
  step(`the fleet coverage sentence marks each machine: ${coverage}`);
  // The registry behind the sheet is Access's; close the sheet before reading the rows.
  await page.keyboard.press('Escape');
  try {
    await tokensDoor.waitFor({ state: 'detached', timeout: waitBudget(5_000) });
  } catch {
    // Under a loaded runner the 390 reflow can swallow the Escape key while the sheet is still
    // settling; the close button is the same dismissal and this step is about the fleet form's
    // coverage sentence, not about which control closed it.
    await page.locator('.sheet-close').first().click();
    await tokensDoor.waitFor({ state: 'detached', timeout: waitBudget(5_000) });
  }
  // **THE RECORD NAMES THE MACHINES.** A count alone sent the operator minting another token to
  // answer "does this one cover 84T3LIN?"; the count is the row's fact (backlog item 3) and the
  // machine names are one press behind it, so the gate opens the row and reads them there.
  const fleetScopeRow = access390.getByRole('row', { name: /zss-harness-20261106-fleet/ });
  const fleetFace = await fleetScopeRow.innerText();
  if (!/\d+ machines? · /.test(fleetFace)) {
    throw new Error(`the fleet token's row stated no reach count: ${JSON.stringify(fleetFace)}`);
  }
  await fleetScopeRow.locator('.token-disclosure').click();
  const fleetScopeText = await page.locator('.token-record').first().innerText();
  if (!fleetScopeText.includes(DEVICE.name)) {
    throw new Error(`the fleet token's record did not name the machines: ${JSON.stringify(fleetScopeText)}`);
  }
  // **THE SCOPE CELL NAMES THE DOOR, NOT ONLY THE MACHINES.** A token whose scope names a machine
  // is still refused at that machine's URL when it is a fleet token; the cell must say which door
  // the credential opens, in the same words the 401 uses.
  if (!fleetScopeText.includes('fleet · /mcp/all')) {
    throw new Error(`the fleet token's scope did not name its door: ${JSON.stringify(fleetScopeText)}`);
  }
  const deviceScopeRow = access390.getByRole('row', { name: /gate-laptop/ });
  await deviceScopeRow.locator('.token-disclosure').click();
  const deviceScopeText = await page.locator('.token-record').first().innerText();
  if (!deviceScopeText.includes('device · /mcp/')) {
    throw new Error(`the device token's scope did not name its door: ${JSON.stringify(deviceScopeText)}`);
  }
  // **AT 390 THE NAME IS THE CARD'S WIDTH, NOT A 26 PX SLIVER.** The measured phone put the
  // three-machine scope (337 px) in the card's `auto` column beside the name and squeezed the name
  // cell to 0 px: `zss-harness-20261106-fleet` drew as `zs / har / nes / …` in 26 x 176 px and the
  // row was 414 px tall. Below 640 px the card is one column: the name takes the whole card, the
  // scope sentence wraps under it, then the tools, the action row and the dates. The 1440 card is
  // untouched (the rule is a viewport query), and the name must be whole at both widths.
  await page.waitForTimeout(waitBudget(200));
  const tokenCard390 = await access390.evaluate((access) => {
    const scroller = access.querySelector('.token-table-scroll');
    const box = (element) => {
      const rect = element?.getBoundingClientRect();
      return rect
        ? {
            top: Math.round(rect.top),
            right: Math.round(rect.right),
            bottom: Math.round(rect.bottom),
            width: Math.round(rect.width),
            height: Math.round(rect.height)
          }
        : null;
    };
    return {
      viewport: document.documentElement.clientWidth,
      documentScrollWidth: document.documentElement.scrollWidth,
      sheetRight: Math.round(access.getBoundingClientRect().right),
      scrollerScrollWidth: scroller?.scrollWidth ?? 0,
      scrollerClientWidth: scroller?.clientWidth ?? 0,
      rows: [...access.querySelectorAll('.token-table tbody tr.token-row')].map((row) => {
        const nameCell = row.cells[0];
        const nameBox = row.querySelector('.token-name');
        const strong = nameBox?.querySelector('strong');
        const scopeCell = row.cells[1];
        const actions = row.querySelector('.token-actions');
        // A Range counts the text's line boxes; `strong.getClientRects()` returns the inline's
        // union box, which stays one rect even when the text is a 26 px-wide 176 px-tall sliver.
        let lineRects = [];
        if (strong) {
          const range = document.createRange();
          range.selectNodeContents(strong);
          lineRects = [...range.getClientRects()];
        }
        return {
          name: strong?.textContent?.trim() ?? '',
          cell: box(nameCell),
          nameBox: box(nameBox),
          strong: box(strong),
          strongLines: lineRects.length,
          strongWidths: lineRects.map((rect) => Math.round(rect.width)),
          scope: box(scopeCell),
          row: box(row),
          actionLabels: actions
            ? [...actions.querySelectorAll('button')].map(
                (button) => button.textContent?.trim() ?? ''
              )
            : [],
          actionsDisplay: actions ? getComputedStyle(actions).display : null
        };
      })
    };
  });
  console.log(`browser-gate: tokens at 390: ${JSON.stringify(tokenCard390)}`);
  if (tokenCard390.rows.length !== TOKENS.length) {
    throw new Error(
      `the 390 token card list drew ${tokenCard390.rows.length} rows for ${TOKENS.length} registry tokens`
    );
  }
  const drawnNames = tokenCard390.rows.map((card) => card.name).sort();
  const expectedNames = TOKENS.map((token) => token.name).sort();
  if (drawnNames.join('|') !== expectedNames.join('|')) {
    throw new Error(`the 390 token list dropped a name: ${JSON.stringify(drawnNames)}`);
  }
  // The name is the one field that identifies the credential: its box is the card's width and its
  // text is one line. A 26 px sliver fails both, and it is measured before the row's other boxes.
  for (const card of tokenCard390.rows) {
    if (!card.nameBox || card.nameBox.width <= 200) {
      throw new Error(
        `the 390 token name's box is ${card.nameBox?.width ?? 0} px wide: ${JSON.stringify(card.name)}`
      );
    }
    if (card.strongLines !== 1 || !card.strong || card.strong.height > 30) {
      throw new Error(
        `the 390 token name is drawn in ${card.strongLines} line(s), ` +
          `${card.strong?.width ?? 0}x${card.strong?.height ?? 0} px: ${JSON.stringify(card.name)}`
      );
    }
  }
  for (const card of tokenCard390.rows) {
    if (!card.scope || !card.nameBox || card.scope.top < card.nameBox.bottom) {
      throw new Error(`the 390 scope is not under the name: ${JSON.stringify(card)}`);
    }
    if (card.actionLabels.join('|') !== 'Rotate|Revoke' || card.actionsDisplay === 'none') {
      throw new Error(
        `the 390 card lost its action row: ${JSON.stringify(card.actionLabels)} ` +
          `(${card.actionsDisplay})`
      );
    }
    if (!card.row || card.row.right > tokenCard390.viewport + 1) {
      throw new Error(`the 390 token card is outside the viewport at ${card.row?.right} px`);
    }
  }
  if (tokenCard390.documentScrollWidth > tokenCard390.viewport) {
    throw new Error(
      `the 390 Tokens sheet scrolls sideways: ${tokenCard390.documentScrollWidth} > ` +
        `${tokenCard390.viewport}`
    );
  }
  if (tokenCard390.scrollerScrollWidth > tokenCard390.scrollerClientWidth) {
    throw new Error(
      `the 390 token list scrolls sideways: ${tokenCard390.scrollerScrollWidth} > ` +
        `${tokenCard390.scrollerClientWidth}`
    );
  }
  step(
    `at 390 the token cards are one column: names ` +
      `${tokenCard390.rows.map((card) => `${card.nameBox?.width}px`).join(', ')} wide on one line, ` +
      `scope under each, actions kept, no sideways scroll`
  );
  // The sheet's entrance is 180 ms; the screenshot is the evidence, so wait for it to settle.
  await waitForAnimationsSettled({ root: '.sheet' });
  await page.screenshot({ path: path.join(OUT, '06b-fleet-tokens-390.png') });
  // The three cards are the measured evidence: the name whole, the scope sentence under it.
  await page.locator('.token-table').screenshot({
    path: path.join(OUT, '06c-token-cards-390.png')
  });
  step(
    'from the fleet at 390 the Tokens door opens Access; its Connect sheet states the fixed machine scope and the cards stay one column'
  );
  await clickWorkspace('Activity');
  await page.getByRole('heading', { name: 'Activity' }).waitFor({ timeout: waitBudget(10_000) });
  // **A PAUSED PAGE RESUMES; IT DOES NOT REFRESH (C10).** The measured button reissued the poll's
  // read (`/fleet`, `/audit?limit=1000&device=…`, `/tokens`), and a page paused at 955 rows stayed
  // 955 after the click. The poll and Resume own the two jobs.
  const activityActions = await page.locator('.page-actions button').allTextContents();
  if (activityActions.some((text) => text.trim() === 'Refresh')) {
    throw new Error(`Activity still offers Refresh: ${JSON.stringify(activityActions)}`);
  }
  await page.getByRole('button', { name: 'Pause' }).click();
  const resume390 = page.getByRole('button', { name: /^Resume/ });
  await resume390.waitFor({ timeout: waitBudget(5_000) });
  await resume390.click();
  // **THE TABLE OPENS ON THE SAME AMOUNT OF RECORD AS THE TIMELINE (the thirty-first list).**
  // Measured on the operator's page: the Table built 1,001 rows at once — 17,074 elements and a
  // 41,467 px page in 478 ms — while the Timeline beside it drew 60 behind a door. These two views
  // are one record; this leg counts the rows the Table draws and fails if the wall comes back.
  const tableFold = await page.evaluate(() => {
    const rows = [...document.querySelectorAll('tr.audit-row')];
    const doors = [...document.querySelectorAll('.audit-more')].map((button) =>
      (button.textContent ?? '').replace(/\s+/g, ' ').trim()
    );
    return { rows: rows.length, doors: doors.slice(0, 3), elements: document.querySelectorAll('*').length };
  });
  if (tableFold.rows > 120) {
    throw new Error(`the Table draws ${tableFold.rows} rows at once; a day opens on its newest 60`);
  }
  if (tableFold.doors.length === 0) {
    throw new Error('the Table draws no door for the rest of its day');
  }
  step(
    `the Table opens on ${tableFold.rows} rows with ${tableFold.doors.length} door(s): ${tableFold.doors.join(' / ')}`
  );

  step('Activity offers no Refresh: Pause/Resume is the paused page\'s one way back');
  await page.getByRole('tab', { name: 'Table' }).click();
  const firstAuditRow = page.locator('.audit-row').first();
  await firstAuditRow.waitFor({ timeout: waitBudget(10_000) });
  const audit390 = await page.evaluate(() => {
    const row = document.querySelector('.audit-row');
    const runRow = [...document.querySelectorAll('.audit-row')].find((entry) =>
      entry.textContent?.includes('runs.exec')
    );
    const button = row?.querySelector('.audit-disclosure');
    const scroller = row?.closest('.table-scroll');
    const deviceCell = row?.cells[1];
    const runDeviceCell = runRow?.cells[1];
    const short = deviceCell?.querySelector('.audit-device-short');
    const rect = (element) => {
      const box = element.getBoundingClientRect();
      return {
        left: Math.round(box.left),
        right: Math.round(box.right),
        width: Math.round(box.width)
      };
    };
    const rowBox = row?.getBoundingClientRect();
    const deviceBox = deviceCell?.getBoundingClientRect();
    const recordViewport = document.querySelector('main#main')?.getBoundingClientRect() ?? null;
    const toolbar = document.querySelector('.audit-toolbar')?.getBoundingClientRect() ?? null;
    const fold = document.querySelector('details.audit-filter-fold');
    const visible = (element) => {
      if (element.getClientRects().length === 0) return false;
      if (typeof element.checkVisibility !== 'function') return true;
      return element.checkVisibility({ checkVisibilityCSS: true, contentVisibilityAuto: true });
    };
    const toolbarControls = toolbar
      ? [...document.querySelector('.audit-toolbar').querySelectorAll('summary')].filter(visible)
      : [];
    return {
      viewport: document.documentElement.clientWidth,
      documentScrollWidth: document.documentElement.scrollWidth,
      rowTop: Math.round(rowBox?.top ?? 0),
      rowBottom: Math.round(rowBox?.bottom ?? 0),
      visibleBottom: Math.round(Math.min(recordViewport?.bottom ?? 0, innerHeight)),
      toolbarHeight: Math.round(toolbar?.height ?? 0),
      toolbarControls: toolbarControls.map((entry) => entry.textContent?.trim() ?? ''),
      foldOpen: fold ? fold.open : null,
      firstCellHasButton: row?.cells[0]?.contains(button ?? null) ?? false,
      disclosure: button ? rect(button) : null,
      scroller: scroller
        ? {
            ...rect(scroller),
            scrollWidth: scroller.scrollWidth,
            clientWidth: scroller.clientWidth
          }
        : null,
      device: {
        short: short?.textContent?.trim() ?? null,
        text: deviceCell?.textContent?.trim() ?? null,
        title: deviceCell?.getAttribute('title') ?? null,
        runTitle: runDeviceCell?.getAttribute('title') ?? null,
        cellWidth: Math.round(deviceBox?.width ?? 0),
        cellHeight: Math.round(deviceBox?.height ?? 0),
        rowHeight: Math.round(rowBox?.height ?? 0)
      }
    };
  });
  console.log(
    `browser-gate: audit at 390: disclosure ${JSON.stringify(
      audit390.disclosure
    )}, viewport ${audit390.viewport}/${audit390.documentScrollWidth}, scroller ${
      audit390.scroller?.scrollWidth
    }/${audit390.scroller?.clientWidth}, first-cell ${audit390.firstCellHasButton}, ` +
      `device ${JSON.stringify(audit390.device)}`
  );
  // **THE PHONE'S DEVICE CELL NAMES THE MACHINE IN ONE OR TWO LINES.** The measured cell held
  // "DESKTOP-9VH92BJ console" in 67 px and grew the row to 91 px. The full name stays the cell's
  // accessible name and its title; the drawn string is the tail the three machines do not share.
  if (audit390.device.short !== '9VH92BJ') {
    throw new Error(
      `the 390 device cell drew ${JSON.stringify(
        audit390.device.short ?? audit390.device.text
      )} instead of the tail "9VH92BJ"`
    );
  }
  if (!audit390.device.title?.includes('DESKTOP-9VH92BJ')) {
    throw new Error(`the 390 device cell's title is ${JSON.stringify(audit390.device.title)}`);
  }
  if (!audit390.device.runTitle?.includes('DESKTOP-9VH92BJ')) {
    throw new Error(`the run row's device title is ${JSON.stringify(audit390.device.runTitle)}`);
  }
  await assertReadableControls('.activity-record', 'Phone audit record'); // A3 intentionally uses three labelled areas per record.
  const fullNameCells = await page.getByRole('cell', { name: 'DESKTOP-9VH92BJ', exact: true }).count();
  if (fullNameCells === 0) {
    throw new Error('the full machine name is not the device cell\'s accessible name at 390');
  }
  step(
    `at 390 one ${audit390.toolbarHeight} px filter row (${audit390.toolbarControls.join(', ')}) ` +
      `and the first card y=${audit390.rowTop}–${audit390.rowBottom} above the visible record viewport bottom at ` +
      `${audit390.visibleBottom}; the device cell draws "${audit390.device.short}" with the full name ` +
      `in its title (row ${audit390.device.rowHeight} px, cell ` +
      `${audit390.device.cellWidth}×${audit390.device.cellHeight}, was 67×91)`
  );
  // **THE CONTROLS START ABOVE THE FOLD AND THE FIRST ROW IS NOT CUT.** The measured phone put the
  // first row at y=746 with the rail at 781: one line of the card showed and the rest sat under the
  // bar. The one filter row (`Filters` + `Export`) is 43 px, and the first card must end above the
  // rail, not merely start above it.
  await assertReadableControls('.audit-toolbar', 'Phone audit filters');
  if (
    audit390.toolbarControls.length !== 2 ||
    !audit390.toolbarControls.some((text) => text.startsWith('Filters')) ||
    !audit390.toolbarControls.some((text) => text.startsWith('Export'))
  ) {
    throw new Error(
      `the 390 filter row drew ${JSON.stringify(audit390.toolbarControls)}, not Filters and Export`
    );
  }
  if (audit390.foldOpen !== false) {
    throw new Error('the 390 filter fields are not folded by default');
  }
  if (audit390.rowTop >= audit390.visibleBottom) {
    throw new Error(
      `the 390 first audit row starts at y=${audit390.rowTop}, below the rail at ` +
        `${audit390.visibleBottom}`
    );
  }
  if (audit390.rowBottom > audit390.visibleBottom) {
    throw new Error(
      `the 390 first audit row ends at y=${audit390.rowBottom}, under the rail at ` +
        `${audit390.visibleBottom}`
    );
  }
  if (!audit390.firstCellHasButton) {
    throw new Error('the audit disclosure is not in the row\'s first cell at 390');
  }
  if (
    !audit390.disclosure ||
    audit390.disclosure.left < 0 ||
    audit390.disclosure.right > audit390.viewport
  ) {
    throw new Error('the audit disclosure is outside the viewport at 390');
  }
  if (
    audit390.documentScrollWidth > audit390.viewport ||
    !audit390.scroller ||
    audit390.scroller.scrollWidth > audit390.scroller.clientWidth
  ) {
    throw new Error('the audit table still scrolls sideways at 390');
  }
  // The measured opener is the real one: it opens the record with no horizontal scroll.
  const disclosure390 = firstAuditRow.locator('button.audit-disclosure');
  if ((await disclosure390.getAttribute('aria-expanded')) === 'true') {
    await disclosure390.click();
    await page.waitForTimeout(waitBudget(150));
  }
  await disclosure390.click();
  const recordInspectorId390 = await disclosure390.getAttribute('aria-controls');
  if (!recordInspectorId390) throw new Error('The table record disclosure has no owned inspector');
  const tableInspector390 = page.locator(`.activity-inspector:not(.is-empty)[id=${JSON.stringify(recordInspectorId390)}]`);
  await tableInspector390.locator('.audit-record').waitFor({ state: 'visible', timeout: waitBudget(5_000) });
  const recordLabels390 = await tableInspector390.locator('.audit-record-facts dt').allTextContents();
  if (['Status', 'Detail', 'Time', 'Machine', 'Token', 'Tool'].some((label) => !recordLabels390.includes(label))) throw new Error('The selected table record lost its outcome/context fields');
  await page.screenshot({ path: path.join(OUT, '07-audit-390.png') });
  await tableInspector390.getByRole('button', { name: 'Close evidence', exact: true }).click();
  if (!await disclosure390.evaluate((node) => node === document.activeElement)) throw new Error('Closing the table inspector lost native focus on its record');
  step('at 390 the audit opener is in the first cell; its separate inspector preserves outcome/context and restores its trigger');

  // **A PRESET IS A REQUEST, NOT A LOCAL FILTER.** The Time control used to narrow the 1,000-line
  // window in the browser and fire nothing. `Last hour` must ask `/audit?from=&to=`, and the
  // sentence above the rows must name the range and the count the answer actually held.
  // **THE PHONE FOLDS THE FIELDS, NOT THE FILTERS.** `Filters` is one press away and the count is
  // on its summary; the range control is inside it (audit-41 F4).
  await page.locator('.audit-filter-fold > summary').click();
  await page.getByLabel('When').waitFor({ state: 'visible', timeout: waitBudget(5_000) });
  const rangeRequestsBefore = state.rangeRequests;
  await page.getByLabel('When').selectOption('hour');
  await page.waitForFunction(
    () => document.querySelector('.audit-cap')?.textContent?.startsWith('Showing '),
    null,
    { timeout: waitBudget(10_000) }
  );
  if (state.rangeRequests !== rangeRequestsBefore + 1) {
    throw new Error(
      `the preset fired ${state.rangeRequests - rangeRequestsBefore} range requests, not one`
    );
  }
  if (state.lastRange.to - state.lastRange.from !== 3_600_000) {
    throw new Error(`the preset asked for ${JSON.stringify(state.lastRange)}, not one hour`);
  }
  const rangeSentence390 = (await page.locator('.audit-cap').textContent())?.trim() ?? '';
  const rangeMatch = /^Showing (.+), (\d+) records?$/.exec(rangeSentence390);
  if (!rangeMatch) {
    throw new Error(`the range sentence read ${JSON.stringify(rangeSentence390)}`);
  }
  // **THE SENTENCE NAMES THE RANGE THE REQUEST ASKED FOR.** At 00:30 "Last hour" spans two local
  // days, and the sentence says `11-06 23:30 – 11-07 00:30`; checking a single-date shape would
  // call that correct sentence a failure until 01:00.
  const namedRange = rangeText(state.lastRange.from, state.lastRange.to);
  if (rangeMatch[1] !== namedRange) {
    throw new Error(
      `the range sentence named ${JSON.stringify(rangeMatch[1])}, ` +
        `the answer's range was ${JSON.stringify(namedRange)}`
    );
  }
  const rangeRows = await page.locator('.audit-row').count();
  if (Number(rangeMatch[2]) !== state.lastRange.count || rangeRows !== state.lastRange.count) {
    throw new Error(
      `the sentence and rows counted ${rangeMatch[2]}/${rangeRows}, the answer held ` +
        `${state.lastRange.count}`
    );
  }
  const rangeHash = await page.evaluate(() => window.location.hash);
  if (rangeHash !== `#activity?from=${state.lastRange.from}&to=${state.lastRange.to}`) {
    throw new Error(`the range is not in the address: ${rangeHash}`);
  }
  await page.screenshot({ path: path.join(OUT, '07e-range-390.png') });
  step(
    `at 390 "Last hour" asked /audit?from=&to= and stated ${JSON.stringify(rangeSentence390)} ` +
      `over ${rangeRows} rows; the range is in the fragment`
  );

  // **THE COUNT NAMES THE FILTER, NOT ONLY THE WINDOW.** The measured 390 page drew 0 rows and said
  // `29 lines` above `No calls match`: the count was the range's, not the filter's. With `Failed`
  // chosen and no failure in this range, the sentence still counts the range's lines and names the
  // filter's zero, and the empty state says the filter found nothing.
  const rangeCount = state.lastRange.count;
  await page.getByLabel('Status').selectOption('failed');
  await page.waitForFunction(
    (count) =>
      (document.querySelector('.audit-cap')?.textContent ?? '').includes(
        `0 of the ${count} calls match the filters`
      ),
    rangeCount,
    { timeout: waitBudget(10_000) }
  );
  const filteredCap = (await page.locator('.audit-cap').textContent())?.trim() ?? '';
  // ux-copy-audit.md:41 (#6): the filter counts "calls", not "lines". The line total and the
  // zero-of filter count are still asserted separately; only the noun follows the approved copy.
  if (
    !new RegExp(
      `^Showing .+, ${rangeCount} records?; 0 of the ${rangeCount} calls? match(es)? the filters$`
    ).test(filteredCap)
  ) {
    throw new Error(`the filtered range sentence read ${JSON.stringify(filteredCap)}`);
  }
  if ((await page.locator('.audit-row').count()) !== 0) {
    throw new Error('the Failed filter drew rows in a range with no failed line');
  }
  const filteredEmpty = (await page.locator('.audit-empty').innerText()).trim();
  if (!/^No calls match /.test(filteredEmpty)) {
    throw new Error(`the filtered empty state read ${JSON.stringify(filteredEmpty)}`);
  }
  // **AN EMPTY STATE'S NUMBERS COME OFF THE RENDERED ELEMENT, NOT OFF THE SHEET (the hundred-and-thirteenth list).**
  // A `gap` can be right in the rule and overridden by a later block; a radius can be inherited from a parent. The
  // atom says an empty INSIDE a card draws NO surface and the atom's GAP — measured here, because the sheet cannot
  // answer it. This is the leg the previous list left open.
  const emptyShape = await page.evaluate(() => {
    const el = document.querySelector('.audit-empty');
    if (!el) return null;
    const s = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    return { radius: s.borderTopLeftRadius, pad: s.padding, gap: s.rowGap,
      bg: s.backgroundColor, shadow: s.boxShadow, border: s.borderTopWidth,
      w: Math.round(r.width), h: Math.round(r.height),
      wayBack: [...el.querySelectorAll('button')].map((b) => (b.textContent ?? '').trim()) };
  });
  if (emptyShape === null) throw new Error('the filtered table drew no empty state to measure');
  const EMPTY_GAP = 12;
  if (parseFloat(emptyShape.gap) !== EMPTY_GAP) {
    throw new Error(`the in-card empty's rendered gap is ${emptyShape.gap}, the atom says ${EMPTY_GAP}px`);
  }
  if (emptyShape.bg !== 'rgba(0, 0, 0, 0)' || emptyShape.shadow !== 'none' || parseFloat(emptyShape.border) !== 0) {
    throw new Error(
      `the in-card empty draws a surface of its own: bg ${emptyShape.bg}, shadow ${emptyShape.shadow}, ` +
        `border ${emptyShape.border}`
    );
  }
  if (!emptyShape.wayBack.some((t) => /clear/i.test(t))) {
    throw new Error(`the in-card empty has no way back; its controls are ${JSON.stringify(emptyShape.wayBack)}`);
  }
  await page.screenshot({ path: path.join(OUT, '07e-filtered-range-390.png') });
  step(
    `at 390 the filtered range says ${JSON.stringify(filteredCap)} over 0 rows, and the empty ` +
      `state names the filter; RENDERED it is ${emptyShape.w}x${emptyShape.h} with a ${emptyShape.gap} gap, ` +
      'no surface of its own and a ' +
      JSON.stringify(emptyShape.wayBack[0]) +
      ' way back'
  );
  await page.getByLabel('Status').selectOption('all');

  // **THE RANGE THAT WAS DRAWN IS THE RANGE THAT LEAVES.** Export is beside Time and asks the
  // console's own route for the same two bounds; it must not save a different window or filter.
  const exportRequestsBefore = state.exportRequests;
  const exportAnswered = page.waitForResponse(
    (response) => new URL(response.url()).pathname === '/audit/export',
    { timeout: waitBudget(10_000) }
  );
  await page.locator('.audit-export-menu > summary').click();
  // The audit toolbar is the export surface: the summary and the format buttons inside its
  // popover are measured together while the menu is open.
  await assertTouchTargets('.audit-toolbar', 'Phone audit export menu', { strict: ['.audit-export-summary'] });
  await page
    .getByRole('button', { name: /^Export JSONL: the drawn range/ })
    .click();
  const exportResponse = await exportAnswered;
  if (state.exportRequests !== exportRequestsBefore + 1) {
    throw new Error(
      `Export made ${state.exportRequests - exportRequestsBefore} export requests, not one`
    );
  }
  if (
    state.lastExport.from !== state.lastRange.from ||
    state.lastExport.to !== state.lastRange.to
  ) {
    throw new Error(
      `Export asked for ${JSON.stringify(state.lastExport)}, the drawn range is ` +
        `${JSON.stringify(state.lastRange)}`
    );
  }
  const exportDisposition = exportResponse.headers()['content-disposition'] ?? '';
  if (
    exportResponse.status() !== 200 ||
    !exportDisposition.includes('summrise-audit-') ||
    !exportDisposition.endsWith('.ndjson"')
  ) {
    throw new Error(
      `Export answered ${exportResponse.status()} with ${JSON.stringify(exportDisposition)}`
    );
  }
  step(
    `at 390 Export asked /audit/export for the drawn ${state.lastExport.from}–` +
      `${state.lastExport.to} and received ${JSON.stringify(exportDisposition)}`
  );

  // **A REFUSAL IS AN ALERT, AND IT ENDS WITH ITS RANGE.** The route's 413 is a sentence the
  // operator must see: the gate answers one, and the page must draw it in the console's alert
  // surface with a Dismiss — not the muted hint that outlived the range. Clear resets the range and
  // must take the sentence with it.
  state.refuseExport = true;
  await page.locator('.audit-export-menu > summary').click();
  await page.getByRole('button', { name: /^Export JSONL: the drawn range/ }).click();
  const refusal = page.locator('.alert-inline[role="alert"]');
  await refusal.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  const refusalText = (await refusal.innerText()).trim();
  // The page's own sentence says what failed and the next step; the route's words are the title's
  // evidence (copy-followup), not the visible line.
  if (!refusalText.includes('The console refused this export. Narrow the range and try again.')) {
    throw new Error(`the refusal alert read ${JSON.stringify(refusalText)}`);
  }
  const refusalCause = await refusal.locator('[title]').getAttribute('title');
  if (!refusalCause?.includes('the range holds more lines than the console will scan')) {
    throw new Error(`the refusal's cause was ${JSON.stringify(refusalCause)}`);
  }
  if ((await refusal.getAttribute('class') ?? '').includes('hint')) {
    throw new Error('the refusal still wears the hint surface');
  }
  if ((await page.getByRole('button', { name: 'Dismiss' }).count()) === 0) {
    throw new Error('the refusal alert has no Dismiss');
  }
  await page.screenshot({ path: path.join(OUT, '07f-export-refusal-390.png') });
  await page.getByRole('button', { name: 'Clear' }).first().click();
  // R4: wait for the refusal alert the Clear answers to leave the DOM; the assertion below still
  // decides whether the refusal ended with its range, exactly as the 800 ms sleep did.
  await waitForCondition(
    () => page.evaluate(() => document.querySelectorAll('.alert-inline[role="alert"]').length === 0),
    { timeout: 10_000 }
  );
  if ((await page.locator('.alert-inline[role="alert"]').count()) !== 0) {
    throw new Error('the refusal alert survived the range it answered for');
  }
  state.refuseExport = false;
  step('a refused export draws an alert, and Clear ends it with its range');

  // The fleet row's door opens the offline machine on the Device's landing tab. The token form
  // below reads the console's static catalogue, so the machine's silence no longer causes a read.
  await clickWorkspace('Overview');
  await page.getByRole('button', { name: /^Open DESKTOP-14RJCR8/ }).click();
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/terminal', null, { timeout: waitBudget(10_000) });
  // The legs below measure the Machine tab's controls (the phone minimum, the machine menu), the
  // page the retired offline advice used to leave open.
  await page.locator('nav.device-tabs').getByRole('button', { name: 'Machine', exact: true }).click();
  await page.getByRole('heading', { name: 'Machine operations', exact: true, level: 2 }).waitFor({ timeout: waitBudget(10_000) });
  // **A THUMB IS NOT A CURSOR (the twenty-ninth list, items 1 and 3).** Measured on the operator's
  // phone: every one of Home's 25 controls in `main` was under the A3 40 px phone minimum — `Tokens` and `Add a machine`
  // at 30 px, the fleet row's name door at 26 px, and the audit table's per-record opener at
  // 24 x 28 px. The phone now has one rule that says a control is at least 40 px tall, and this
  // leg counts the ones that are not. It runs with a coarse pointer, because that is when the rule
  // is meant to apply — a desktop narrowed to 390 px is not a phone.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(waitBudget(400));
  const phoneTouch = await page.evaluate(() => {
    const targets = [
      ...document.querySelectorAll('main button, main a[href], main summary, main input')
    ].filter((element) => {
      const box = element.getBoundingClientRect();
      return box.width > 0 && box.height > 0;
    });
    const under = targets.filter((element) => {
      const target = element.matches('input[type=checkbox], input[type=radio]') ? element.closest('label') ?? element : element;
      return target.getBoundingClientRect().height < 39.99;
    });
    return {
      coarse: window.matchMedia('(pointer: coarse)').matches,
      targets: targets.length,
      under40: under.length,
      shortest: targets
        .map((element) => ({
          text: (element.getAttribute('aria-label') || element.textContent || '')
            .replace(/\s+/g, ' ')
            .trim()
            .slice(0, 20),
          height: Math.round(element.getBoundingClientRect().height)
        }))
        .sort((a, b) => a.height - b.height)
        .slice(0, 4)
    };
  });
  if (!phoneTouch.coarse) {
    throw new Error('the phone leg is not a coarse pointer: hasTouch is off, so the touch rules are not in force');
  }
  if (phoneTouch.under40 !== 0) {
    throw new Error(`the phone's controls are under the A3 40 px phone minimum: ${JSON.stringify(phoneTouch)}`);
  }
  step(
    `the phone's controls measure >= 40 px (${phoneTouch.targets} targets, ${phoneTouch.under40} under, coarse pointer ${phoneTouch.coarse})`
  );
  // The census is the two-axis, 44px reading of the same surfaces: report the remaining offenders,
  // pin the named ones. The topbar census is where the ☰ drawer door is measured.
  await assertTouchTargets('main', 'Phone main');
  await assertTouchTargets('.topbar', 'Phone topbar', { strict: ['.workspace-nav-toggle'] });
  await assertTouchTargets('.mobile-tabbar', 'Phone tab bar');

  // **THE CARD IS THE DOOR ON THE PHONE (the twenty-ninth list, item 2).** Measured before this:
  // a fleet row was 358 x 103 px and the name link inside it 156 x 26 — 11% of the card — and
  // tapping the card's body at its centre hit `.fleet-status` and navigated nowhere. The link now
  // covers the card, and this leg measures both the coverage and the tap.
  // The previous legs left the page on a machine's tab; the fleet table is Home's.
  await clickWorkspace('Machines');
  await page.getByRole('heading', { name: 'Machines', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  await page.locator('.fleet-table tbody tr').first().waitFor({ timeout: waitBudget(10_000) });
  // **THE FIRST CARD MUST BE ON SCREEN FOR A TAP TO BE MEASURABLE.** `elementFromPoint` answers
  // `null` for a point outside the viewport, which read as "the tap missed" on a page whose table
  // simply started below the fold (the legend row), so the card is scrolled into view first.
  await page.locator('.fleet-table tbody tr').first().scrollIntoViewIfNeeded();
  await page.waitForTimeout(waitBudget(400));
  const measureFleetCard = (row) => {
    const card = row.getBoundingClientRect();
    const door = row.querySelector('button.fleet-open');
    const more = row.querySelector('.row-menu > summary');
    const failed = [...row.querySelectorAll('button.fleet-failed')];
    const actions = [more, ...failed].filter(Boolean);
    const actionRects = actions.map((target) => target.getBoundingClientRect());
    const inRect = (point, rect) => point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom;
    const ownedHit = (target, x, y) => {
      if (!target || !row.contains(target)) return false;
      const hit = document.elementFromPoint(x, y);
      return inRect({ x, y }, target.getBoundingClientRect()) &&
        !!hit && (hit === target || target.contains(hit));
    };
    const primaryHit = (x, y) => !!door && document.elementFromPoint(x, y)?.closest('button.fleet-open') === door;
    const intendedHit = (x, y) => primaryHit(x, y) || actions.some((target) => ownedHit(target, x, y));
    const centreHits = (target) => {
      const rect = target?.getBoundingClientRect();
      return !!rect && ownedHit(target, rect.x + rect.width / 2, rect.y + rect.height / 2);
    };
    const centre = { x: card.x + card.width / 2, y: card.y + card.height / 2 };
    const grid = [];
    for (let y = 0; y < 16; y += 1) {
      for (let x = 0; x < 16; x += 1) {
        grid.push({ x: card.x + card.width * (x + 0.5) / 16, y: card.y + card.height * (y + 0.5) / 16 });
      }
    }
    // Choose solely by geometry before checking any hit: never search for a passing point.
    const outsideActions = (point) => !actionRects.some((rect) => inRect(point, rect));
    const nearest = grid.filter(outsideActions).sort((a, b) =>
      ((a.x - centre.x) ** 2 + (a.y - centre.y) ** 2) -
      ((b.x - centre.x) ** 2 + (b.y - centre.y) ** 2) || a.y - b.y || a.x - b.x);
    const bodyPoint = outsideActions(centre) ? centre : nearest[0] ?? null;
    const covered = grid.filter((point) => intendedHit(point.x, point.y)).length;
    return { coverage: covered / 256 * 100,
      centreOwnsAction: intendedHit(centre.x, centre.y),
      bodyPoint, bodyIsTheDoor: !!bodyPoint && primaryHit(bodyPoint.x, bodyPoint.y),
      moreHeight: more?.getBoundingClientRect().height ?? 0,
      moreOwnsCentre: centreHits(more), failedOwnCentres: failed.every(centreHits),
      name: row.querySelector('.fleet-name')?.textContent?.trim() ?? '',
      label: door?.getAttribute('aria-label') ?? '',
      current: document.querySelector('.machine-menu-label')?.textContent?.trim() ?? '' };
  };
  const measuredCards = [];
  for (const row of await page.locator('.fleet-table tbody tr').all()) {
    await row.scrollIntoViewIfNeeded();
    measuredCards.push(await row.evaluate(measureFleetCard));
  }
  const cardDoor = { rows: measuredCards.length, worst: Math.min(...measuredCards.map((row) => row.coverage)),
    centreOnAction: measuredCards.filter((row) => row.centreOwnsAction).length,
    bodyOnDoor: measuredCards.filter((row) => row.bodyIsTheDoor).length,
    moreHeight: Math.min(...measuredCards.map((row) => row.moreHeight)) };
  if (cardDoor.worst < 95) {
    throw new Error(
      `the phone's fleet card is not the door (worst coverage ${cardDoor.worst}%): ${JSON.stringify(cardDoor)}`
    );
  }
  if (cardDoor.centreOnAction !== cardDoor.rows || cardDoor.bodyOnDoor !== cardDoor.rows) {
    throw new Error(
      `the phone's fleet card has an unowned centre or nonprimary body point: ${JSON.stringify({ cardDoor, measuredCards })}`
    );
  }
  if (cardDoor.moreHeight < 40 || measuredCards.some((row) => !row.moreOwnsCentre || !row.failedOwnCentres)) {
    throw new Error(`the phone's fleet card stole an independent action or its 40 px More target: ${JSON.stringify(measuredCards)}`);
  }
  // ux-interaction-a11y.md:98-110 (F3): selection moves to aria-pressed so the rail keeps the
  // document's one aria-current. Assert exactly one pressed fleet door, strictly as before.
  const currentCard = page.locator('.fleet-table tbody tr').filter({ has: page.locator('button.fleet-open[aria-pressed="true"]') });
  if (await currentCard.count() !== 1) throw new Error('the fleet must identify exactly one current card before its body tap');
  await currentCard.scrollIntoViewIfNeeded();
  const currentDoor = await currentCard.evaluate(measureFleetCard);
  if (!currentDoor.name || currentDoor.current !== currentDoor.name || currentDoor.label !== `Open ${currentDoor.name}`) {
    throw new Error(`the current fleet card has inconsistent machine identity: ${JSON.stringify(currentDoor)}`);
  }
  if (!currentDoor.bodyPoint || !currentDoor.bodyIsTheDoor) {
    throw new Error(`the current fleet card's fresh body point is missing or not primary: ${JSON.stringify(currentDoor)}`);
  }
  await page.mouse.click(currentDoor.bodyPoint.x, currentDoor.bodyPoint.y);
  // The Device h1 names the destination; the opened machine is the status line under it.
  await page.waitForFunction((name) => document.querySelector('.device-status-name')?.textContent?.trim() === name, currentDoor.name, { timeout: waitBudget(10_000) });
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/terminal', null, { timeout: waitBudget(10_000) });
  await clickWorkspace('Machines');
  await page.getByRole('heading', { name: 'Machines', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  await page.getByRole('button', { name: currentDoor.label, exact: true }).and(page.locator('[aria-pressed="true"]')).waitFor({ timeout: waitBudget(10_000) });
  step(
    `the phone's fleet card is one door: every card ${cardDoor.worst}%+ covered, all ${cardDoor.rows} centres ` +
      `land on their owned action and every geometric body point lands on the door; More is ${cardDoor.moreHeight} px; ` +
      `the current card's body opened ${currentDoor.name} and returned to Machines with selection preserved`
  );

  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **THE MACHINE MENU DOES NOT OFFER WHAT IS ALREADY SHOWING (the twenty-seventh list, item 1).**
  // The measured menu read `DESKTOP-9VH92BJ online · v0.3.292` in its summary and then drew the same
  // words as its second row: five rows, four choices. The summary names the machine in force, so a
  // row is a machine you could switch TO.
  await page.locator('.machine-menu').click();
  await page.waitForTimeout(waitBudget(400));
  const machineMenu = await page.evaluate(() => {
    const menu = document.querySelector('.machine-menu');
    const summary = menu.querySelector('summary');
    const summaryLabel = summary.textContent.replace(/\s+/g, ' ').trim();
    const current = menu.querySelector('summary .machine-menu-label')?.textContent?.trim() ?? null;
    const rows = [...menu.querySelectorAll('.machine-pop button:not(.picker-service)')].map((b) => ({
      text: b.textContent.replace(/\s+/g, ' ').trim(),
      name: b.querySelector('.machine-pop-name')?.textContent?.trim() ?? null
    }));
    return { summaryLabel, current, rows };
  });
  if (!machineMenu.current) throw new Error('the machine menu names no current machine');
  const echoes = machineMenu.rows.filter((row) => row.name === machineMenu.current);
  if (echoes.length !== 0) {
    throw new Error(
      `the machine menu re-offered the machine already in the summary (${machineMenu.current}): ` +
        JSON.stringify(echoes)
    );
  }
  if (machineMenu.rows[0]?.text !== 'All machines') {
    throw new Error(`the machine menu's first row is ${JSON.stringify(machineMenu.rows[0])}`);
  }
  step(
    `the machine menu names ${machineMenu.current} once and lists ${machineMenu.rows.length} choices ` +
      `(${machineMenu.rows.map((row) => row.name ?? row.text).join(', ')})`
  );
  // The topbar's machine menu is a touch surface too; its rows are reported, not pinned.
  await assertTouchTargets('.machine-pop', 'Phone machine menu');
  await page.keyboard.press('Escape');
  await page.waitForTimeout(waitBudget(200));

  // **THE OFFLINE TOKEN FORM COUNTS THE STATIC CATALOGUE AND STILL COVERS THE MACHINE.** D1/O21:
  // the catalogue is `GET /tools`, independent of reachability, so the offline machine draws the
  // served count like any other, stays marked and covered by its fleet silence, and gets no
  // failed-read notice, no Retry, and no static-fallback label.
  await page.locator('.account > summary').click();
  await page.locator('.account').getByRole('button', { name: 'Manage tokens', exact: true }).click();
  // Tokens is the Access destination now; the mint form is the sheet's, one press from the page.
  await page.getByRole('heading', { name: 'Access', level: 1, exact: true }).waitFor({ timeout: waitBudget(10_000) });
  await page.getByRole('button', { name: 'Connect a client', exact: true }).first().click();
  const offlineTokens = page.getByRole('dialog', { name: 'Connect a client' });
  await offlineTokens.waitFor({ timeout: waitBudget(10_000) });
  const offlineCount = offlineTokens.getByText('8 tools · 2 can change this machine', { exact: true });
  await offlineCount.waitFor({ timeout: waitBudget(10_000) });
  step(
    `the offline token form counts the static catalogue: "${(await offlineCount.innerText()).trim()}"`
  );
  const offlineCoverage = offlineTokens.getByText(
    `This token will cover ${OFFLINE_DEVICE.name} (${offlineState390.replace(' · ', ', ')}).`,
    { exact: true }
  );
  await offlineCoverage.waitFor({ timeout: waitBudget(10_000) });
  if ((await offlineTokens.locator('.notice, [role="status"]').count()) !== 0) {
    throw new Error('the offline token form drew a failed-read notice for the static catalogue');
  }
  if ((await offlineTokens.getByRole('button', { name: 'Retry' }).count()) !== 0) {
    throw new Error('the offline token form offered a Retry for the static catalogue');
  }
  // The default preset is All tools; Non-destructive narrows the same served flags to the six
  // tools that do not change the machine, with no live-read or fallback wording.
  await offlineTokens.getByRole('button', { name: 'Non-destructive' }).click();
  await offlineTokens.getByText('6 tools · 0 can change this machine', { exact: true }).waitFor({ timeout: waitBudget(10_000) });
  if ((await offlineTokens.getByText(/static fallback|live list|last tool list/i).count()) !== 0) {
    throw new Error('the offline token form still claims a fallback or live catalogue');
  }
  // The Connect sheet is the dialog surface: inputs, selects, the segmented scope controls and the
  // close button are measured together; the icon-only close is pinned on both axes.
  await assertTouchTargets('.sheet[role="dialog"]', 'Phone Connect sheet', { strict: ['.sheet-close', '.seg button'] });
  await page.screenshot({ path: path.join(OUT, '07c-offline-tokens-390.png') });
  step(
    `the offline token form covers "${OFFLINE_DEVICE.name} (${offlineState390.replace(' · ', ', ')})" ` +
      `and counts 6 non-destructive tools with no fallback note`
  );
  await page.locator('.sheet-close').first().click();
  // The sheet opened from the account menu leaves that `<details>` open; collapse it so the next
  // leg's machine menu is not under the popup.
  await page.locator('.account > summary').click();
  // The Tokens door landed on Access; the next leg measures Overview's machine rows.
  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **THE RECORD'S ROWS LIVE IN ACTIVITY, NOT ON THE MACHINE'S PAGE.** The end leg opens the
  // machine whose 1000-line window holds the measured 974-row day: 283 client calls, 580 console
  // reads and 111 rows no caller was recorded for. The machine's page draws none of the record;
  // Activity draws it once when the destination is taken.
  await page.locator('details.machine-menu > summary').click();
  await page.getByRole('button', { name: 'All machines' }).click();
  await page.getByRole('button', { name: /^Open DESKTOP-7QK3MN2/ }).click();
  await page.waitForFunction(() => window.location.hash.split('?')[0] === '#device/terminal', null, { timeout: waitBudget(10_000) });
  const bigHash = await page.evaluate(() => window.location.hash);
  if (bigHash.split('?')[0] !== '#device/terminal') {
    throw new Error(`the measured row's door landed on ${JSON.stringify(bigHash)}`);
  }
  const bigOffenders = await page.evaluate(() => ({
    rows: document.querySelectorAll('.timeline-row').length,
    headings: document.querySelectorAll('.timeline-day-label').length
  }));
  if (bigOffenders.rows !== 0 || bigOffenders.headings !== 0) {
    throw new Error(`the machine page still draws the record: ${JSON.stringify(bigOffenders)}`);
  }
  await page.screenshot({ path: path.join(OUT, '07c-measured-machine.png') });
  await clickWorkspace('Activity');
  await page.getByRole('heading', { name: 'Activity', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  // The machine chips are part of the wide record header; the phone keeps a narrower row.
  await page.setViewportSize({ width: 1440, height: 960 });
  await page.waitForTimeout(waitBudget(300));
  // The Activity page opens on the fleet's window; the machine's chip is the scope that reads its
  // own 1000-line window, which is where the measured 974 rows are drawn. The view may have been
  // left on the Table by an earlier leg, so the timeline is chosen first.
  const timelineTab = page.getByRole('tab', { name: 'Timeline', exact: true });
  if (
    (await timelineTab.count()) > 0 &&
    (await timelineTab.getAttribute('aria-selected')) !== 'true'
  ) {
    await timelineTab.click();
  }
  const bigChip = page.getByRole('button', { name: 'DESKTOP-7QK3MN2', exact: true });
  await bigChip.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  await bigChip.click();
  await page.waitForFunction(
    (expected) => document.querySelectorAll('.timeline-row').length === expected,
    Math.min(BIG_DRAWABLE, 60),
    { timeout: waitBudget(30_000) }
  );
  // The measured 974-row day is 60 rows and one door now; the door opens the rest in place.
  const bigDoor = page.locator('.timeline-more');
  if ((await bigDoor.count()) !== 1) {
    throw new Error(`the measured day drew ${await bigDoor.count()} doors for 974 rows`);
  }
  await bigDoor.click();
  await page.waitForFunction(
    (expected) => document.querySelectorAll('.timeline-row').length === expected,
    BIG_DRAWABLE,
    { timeout: waitBudget(30_000) }
  );
  const activityRows = await page.locator('.timeline-row').count();
  if (activityRows !== BIG_DRAWABLE) {
    throw new Error(`Activity drew ${activityRows} rows, not the measured ${BIG_DRAWABLE}`);
  }
  const lastBigRow = (await page.locator('.timeline-row').last().textContent())?.trim() ?? '';
  if (!lastBigRow.includes('Unattributed 110')) {
    throw new Error(`the record's last row was ${JSON.stringify(lastBigRow)}`);
  }
  step(
    `the measured machine opens on Terminal with none of the record; Activity draws all ` +
      `${BIG_DRAWABLE} rows of its window`
  );

  // The Access page at 390: the same measured promise for the token row.
  await page.locator('.account > summary').click();
  await page.locator('.account').getByRole('button', { name: 'Manage tokens', exact: true }).click();
  await page.getByRole('heading', { name: 'Access', level: 1, exact: true }).waitFor({ timeout: waitBudget(10_000) });
  const tokenRow390 = page.locator('.access-page .token-table tbody tr').first();
  await tokenRow390.waitFor({ timeout: waitBudget(10_000) });
  await page.waitForTimeout(waitBudget(400));
  const page390 = await page.locator('.access-page').boundingBox();
  const revoke390 = await tokenRow390.getByRole('button', { name: 'Revoke' }).boundingBox();
  if (!page390 || !revoke390) throw new Error('the phone Access page or its Revoke has no box');
  console.log(
    `browser-gate: tokens at 390: Access x ${Math.round(page390.x)}..${Math.round(
      page390.x + page390.width
    )}, Revoke x ${Math.round(revoke390.x)}..${Math.round(revoke390.x + revoke390.width)}`
  );
  if (!inside(revoke390, page390)) {
    throw new Error('the first token\'s Revoke is outside Access at 390');
  }
  await page.screenshot({ path: path.join(OUT, '08-tokens-390.png') });
  step('at 390 the first token\'s Revoke is inside Access, under the token\'s name');

  // **FIRST-SCREEN FACTS: RULE 1 AND RULE 4 SHARE ONE MEASUREMENT.** The product is the subject
  // (rule 1) and disclosure is progressive (rule 4) are both statements about the page as a
  // person first meets it: where the subject sits, how much of the screen chrome takes, how many
  // interactive things and blocks are visible before scrolling. So this reads the open page once
  // and both rules consume the same facts. It is REPORT MODE (P0 calibration): the baseline is
  // recorded to $OUT/first-screen-facts.json and a violation is printed, never thrown, until the
  // measured values have been reviewed and turned into caps.
  //
  // `data-block` coverage is the input that makes "first-screen blocks" countable, and it is
  // declared page by page. DONE: home (fleet-summary, machines, fleet-inventory, recent,
  // attention, enroll). TODO, in this order: machines view extras; activity
  // (filterbar, records, inspector); access (endpoint, clients and tokens, workspace access);
  // the six Device tabs (terminal, screen, files, runs, tools, machine — DEVICE_TABS in
  // Rail.tsx; Overview merged into Machine and Memory into Tools by fix/device-shell); the
  // Connect sheet and the other overlays. Until a page is declared, its wrapper is reported as
  // `unclassified` in the baseline instead of silently counting as zero.
  const firstScreens = [];
  const writeFirstScreenFacts = async () => writeFile(
    path.join(OUT, 'first-screen-facts.json'),
    JSON.stringify({
      inputs: {
        fixture: inputs.fixture,
        htmlSha256: htmlHash,
        viewport: '1280x800 for the 1280 pass (C3); each scene\'s own A3 height otherwise'
      },
      scenes: firstScreens
    }, null, 2) + '\n'
  );
  // The terminal-first-screen budget above owns the name `firstScreen`; this report-mode reader
  // for the generic first-screen facts is its own helper and takes a distinct name.
  const recordFirstScreen = async (label, surface, width) => {
    // C3's first screen is 1280x800 while the A3 matrix runs 1280 at 960, so the height is
    // borrowed for the read and given back: a reflow, not a navigation.
    const ephemeral = width === 1280;
    if (ephemeral) await page.setViewportSize({ width: 1280, height: 800 });
    const facts = await page.evaluate(() => {
      const vw = innerWidth, vh = innerHeight;
      const visible = (el) => !!el && el.getClientRects().length > 0 &&
        el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
        !el.closest('[hidden], [aria-hidden="true"]');
      const inView = (el) => {
        const rect = el.getBoundingClientRect();
        return visible(el) && rect.top < vh && rect.bottom > 0;
      };
      const main = document.querySelector('main#main');
      if (!main) throw new Error('first-screen: the active surface has no main#main');
      const interactive = 'button, summary, input, select, textarea, a[href], [role="button"], [role="tab"]';
      const h1 = main.querySelector('h1');
      const h1Rect = h1 ? h1.getBoundingClientRect() : null;
      const explanation = [...main.querySelectorAll('.page-description, .hint')].find(visible);
      // Horizontal chrome is what takes height above the content. The rail is vertical chrome, the
      // Device tab strip is a column beside the content, and a phone's bottom bar sits at the
      // bottom: all three count as controls, none of them shortens the content's height.
      const topChrome = ['.topbar', '.device-heading']
        .map((selector) => document.querySelector(selector)).filter(visible);
      const chrome = [
        ...topChrome,
        document.querySelector('.workspace-sidebar nav.rail'),
        document.querySelector('.mobile-tabbar'),
        document.querySelector('.device-tabs-wrap')
      ].filter(visible);
      const accent = (el) => {
        const background = getComputedStyle(el).backgroundColor;
        return background === 'rgb(29, 29, 31)' || el.matches('.primary, .accent-solid');
      };
      const chromeControls = chrome.flatMap((region) => [...region.querySelectorAll(interactive)]).filter(inView);
      const mainControls = [...main.querySelectorAll(interactive)].filter(inView);
      const blocks = [...main.querySelectorAll('[data-block]')].filter(inView);
      const unclassified = [...main.children].filter((el) => inView(el) &&
        !el.matches('[data-block], [data-chrome]') &&
        !el.querySelector('[data-block], [data-chrome]'))
        .map((el) => (typeof el.className === 'string' && el.className ? el.className : el.tagName).trim().slice(0, 60));
      const ratio = (value) => Math.round(value * 1000) / 1000;
      const deviceContent = main.querySelector('.device-content');
      return {
        vw, vh,
        h1TopRatio: h1Rect ? ratio(h1Rect.top / vh) : null,
        h1BeforeExplanation: !explanation || !h1Rect || h1Rect.bottom <= explanation.getBoundingClientRect().top,
        mainWidthRatio: ratio(main.getBoundingClientRect().width / vw),
        // The Device tab column lives inside main: this is the width the product actually gets.
        deviceContentWidthRatio: deviceContent ? ratio(deviceContent.getBoundingClientRect().width / vw) : null,
        chromeHeightRatio: ratio(Math.max(0, ...topChrome.map((el) => el.getBoundingClientRect().bottom)) / vh),
        chromeControls: chromeControls.length,
        chromeAccents: chromeControls.filter(accent).length,
        mainControls: mainControls.length,
        blocks: blocks.length,
        blockNames: blocks.map((el) => el.getAttribute('data-block')).filter(Boolean),
        unclassified,
        accentControls: [...main.querySelectorAll('button, a.btn, [role="button"]')]
          .filter((el) => inView(el) && !el.disabled && accent(el))
          .map((el) => (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 40))
      };
    });
    if (ephemeral) await page.setViewportSize({ width: 1280, height: 960 });
    const entry = { kind: 'page', label, surface, width, ...facts };
    firstScreens.push(entry);
    await writeFirstScreenFacts();
    const notes = [];
    if (facts.h1TopRatio === null || facts.h1TopRatio > 0.25) notes.push(`h1.top ${facts.h1TopRatio} > 0.25 vh`);
    const wantedWidth = facts.vw >= 1101 ? 0.75 : facts.vw >= 640 ? 0.85 : 0.99;
    if (facts.mainWidthRatio < wantedWidth) notes.push(`main width ${facts.mainWidthRatio} < ${wantedWidth}`);
    if (facts.chromeAccents > 0) notes.push(`${facts.chromeAccents} accent control(s) in chrome`);
    if (facts.blocks > 4) notes.push(`${facts.blocks} first-screen blocks > 4`);
    if (facts.unclassified.length) notes.push(`undeclared first-screen block(s) ${JSON.stringify(facts.unclassified)}`);
    if (notes.length) console.log(`browser-gate: first-screen report ${label}: ${notes.join('; ')}`);
    return entry;
  };

  // Fill the missing views once, then reuse them for rendered acceptance. Business regression
  // legs above remain the authority for requests/cursors/auth/retention; this matrix measures UI.
  const originalSessions = DEVICE.host.sessions;
  DEVICE.host.sessions = originalSessions.map((entry) => entry.id === 2 ? { ...entry, state: 'active' } : entry);
  await rereadFleet();
  // r48 AX3 (flag-gated, helper-present/enabled direction; same leg/file, no extra step).
  if (ax) {
    await page.evaluate(() => { location.hash = '#device/screen'; });
    await page.waitForFunction(() => {
      const b = document.querySelector('.screen-capture');
      return b instanceof HTMLButtonElement && !b.disabled;
    }, undefined, { timeout: waitBudget(15_000) });
    const { pruned } = await ax.snapshot('ax:screen-capture-disabled', 'screen-capture.ax.jsonl');
    const btns = axFind(pruned, { role: 'button', name: 'Capture screen' });
    if (btns.length !== 1 || btns[0].props.disabled === true) {
      throw new Error(`ax:screen-capture-disabled (helper present) expected button 'Capture screen' present and not disabled, got ${JSON.stringify(btns.map((n) => n.props))}`);
    }
  }
  const surfaces = [
    { name: 'home', hash: '#home', surface: 'home', density: 'overview', ready: '.machine-work-card' },
    { name: 'machines', hash: '#machines', surface: 'machines', density: 'overview', ready: '.fleet-inventory .fleet-row' },
    { name: 'access', hash: '#access', surface: 'access', density: 'overview', ready: '.access-page .token-table' },
    { name: 'activity', hash: '#activity', surface: 'activity', density: 'workspace', ready: '.timeline-row' },
    { name: 'terminal', hash: '#device/terminal', surface: 'terminal', density: 'workspace', ready: '.terminal-page:not([hidden]) .xterm' },
    { name: 'screen', hash: '#device/screen', surface: 'screen', density: 'workspace', ready: '.screen-shot' },
    { name: 'browser', hash: '#device/screen/browser', surface: 'screen', density: 'workspace', ready: '.browser-shot' },
    { name: 'files', hash: '#device/files', surface: 'files', density: 'workspace', ready: '#files-editor' },
    { name: 'runs', hash: '#device/runs', surface: 'runs', density: 'workspace', ready: '.runs-row' },
    { name: 'tools', hash: '#device/tools', surface: 'tools', density: 'overview', ready: '.plugin-name' },
    { name: 'machine', hash: '#device/machine', surface: 'machine', density: 'overview', ready: '.forward-row' }
  ];
  // NO ORPHAN DESTINATION: every contract route has an A3 scene. The Device container is a pattern
  // (`#device/<tab>`) and Screen's Browser second view shares the screen route, so a scene covers a
  // destination when its hash is the route or starts with it.
  for (const entry of CONTRACT_DESTINATIONS.filter((item) => item.kind !== 'container')) {
    if (!surfaces.some((sceneEntry) => sceneEntry.hash === entry.route || sceneEntry.hash.startsWith(entry.route + '/'))) {
      throw new Error(`browser-gate: no A3 scene covers contract destination ${entry.id} (${entry.route})`);
    }
  }
  const scene = (name) => {
    const entry = surfaces.find((entry) => entry.name === name);
    if (!entry) throw new Error(`Unknown A3 scene ${name}`);
    return entry;
  };
  const matrixResults = [];
  const collectRenderedAcceptance = async (label, surface, density, options = {}) => {
    const result = { label, surface, density, options, success: false, error: null };
    try {
      await renderedAcceptance(label, surface, density, options);
      result.success = true;
    } catch (error) {
      result.error = { message: error instanceof Error ? error.message : String(error), stack: error instanceof Error ? error.stack : null };
    }
    if (!result.success) {
      result.screenshot = path.join(OUT, `matrix-failure-${matrixResults.length + 1}-${label}.png`);
      try {
        await page.screenshot({ path: result.screenshot });
      } catch (error) {
        result.screenshotError = { message: error instanceof Error ? error.message : String(error), stack: error instanceof Error ? error.stack : null };
      }
    }
    matrixResults.push(result);
    await writeFile(path.join(OUT, 'matrix-results.json'), JSON.stringify({ attempts: matrixResults }, null, 2) + '\n');
  };
  const inspectActivity = async (label, options = {}) => {
    const opener = page.locator('.timeline-row button.timeline-line').first();
    await opener.click();
    const id = await opener.getAttribute('aria-controls');
    if (!id || await opener.getAttribute('aria-expanded') !== 'true') throw new Error('Activity selection has no owned evidence inspector');
    const selector = `.activity-inspector:not(.is-empty)[id=${JSON.stringify(id)}]`;
    const inspector = page.locator(selector);
    await inspector.locator('.evidence .evidence-result > .evidence-facts').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
    if (!(await inspector.locator('[aria-label="Selected evidence details"]').innerText()).includes('Status')) throw new Error('Selected Activity evidence has no actual outcome');
    await collectRenderedAcceptance(label, 'activity', 'workspace', { ...options, selector });
    await inspector.getByRole('button', { name: 'Close evidence', exact: true }).click();
    if (!await opener.evaluate((node) => node === document.activeElement)) throw new Error('Closing evidence lost native focus on its record');
  };
  const openSurface = async (entry) => {
    await page.evaluate((hash) => { location.hash = hash; }, entry.hash);
    await page.locator(`main[data-ui-surface="${entry.surface}"]`).waitFor({ timeout: waitBudget(10_000) });
    if (entry.name === 'activity') await page.getByRole('tab', { name: 'Timeline', exact: true }).click();
    if (entry.name === 'screen') {
      await page.getByRole('button', { name: 'Machine screen', exact: true }).click();
      await page.getByRole('button', { name: 'Capture screen', exact: true }).click();
    } else if (entry.name === 'browser') {
      await page.getByLabel('Page', { exact: true }).selectOption('gate-browser-page');
      await page.getByRole('button', { name: 'Refresh view', exact: true }).click();
    } else if (entry.name === 'files') {
      await page.getByRole('button', { name: 'notes.txt', exact: true }).click();
    }
    await page.locator(entry.ready).first().waitFor({ state: 'visible', timeout: waitBudget(10_000) });
    if (entry.name === 'machine') await page.waitForFunction(() => {
      const health = document.querySelector('.self-view .self-health');
      return health?.textContent.includes('pid 42421') && health.querySelector('.chip')?.textContent.trim() === 'ok' && [...document.querySelectorAll('.self-view .self-event .self-what')].some((node) => node.textContent.includes('fixture.state.read state.get'));
    }, null, { timeout: waitBudget(10_000) });
    if (entry.name === 'screen' || entry.name === 'browser') {
      await page.waitForFunction((selector) => { const img = document.querySelector(selector); return img instanceof HTMLImageElement && img.complete && img.naturalWidth === 1; }, entry.ready, { timeout: waitBudget(10_000) });
    }

    if (entry.name === 'terminal') await page.locator('.session-card-goal-text').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
    if (entry.name === 'tools') await page.locator('.tool-row').first().waitFor({ timeout: waitBudget(10_000) });
    if (entry.name === 'machine') await page.locator('.service-row').first().waitFor({ timeout: waitBudget(10_000) });
    if (entry.name !== 'terminal' && await page.locator('.terminal-panel').isVisible()) throw new Error(`${entry.name}: hidden terminal became visible`);
  };
  try {
    // **THE DISCLOSURE LADDER (rule 4), REPORT MODE.** The next layer appears only after the
    // previous one is chosen: with no machine, Device is a picker and nothing else; with one, the
    // catalogue is there but a tool's form waits to be asked for. Recorded, not thrown, until the
    // baseline is reviewed.
    const ladder = { kind: 'ladder', steps: [], violations: [], error: null };
    // Clearing the topbar's machine choice is a UI action, not a reload: a reload would replace
    // the live feed with the console's bounded snapshot and could drop rows later legs click.
    const chooseAllMachines = async () => {
      await page.locator('.machine-menu > summary').click();
      await page.locator('.machine-pop').getByRole('button', { name: 'All machines', exact: true }).click();
      await page.locator('.machine-pop').waitFor({ state: 'detached', timeout: waitBudget(5_000) }).catch(() => {});
    };
    try {
      await chooseAllMachines();
      await page.evaluate(() => { location.hash = '#device/tools'; });
      await page.locator('.picker li').first().waitFor({ timeout: waitBudget(30_000) });
      const hidden = {};
      for (const selector of ['.device-tabs', '.tool-row', '[aria-label="Input schema"]', '.term-host:not([hidden])']) {
        hidden[selector] = await page.locator(selector).count();
      }
      ladder.steps.push({ id: 'L0-no-machine', counts: hidden });
      for (const [selector, count] of Object.entries(hidden)) {
        if (count) ladder.violations.push(`L0: ${selector} appeared before a machine was chosen (${count})`);
      }
      await page.locator('.picker li').first().getByRole('button', { name: /^Open / }).click();
      await page.evaluate(() => { location.hash = '#device/tools'; });
      await page.locator('.tool-row').first().waitFor({ timeout: waitBudget(10_000) });
      const formBefore = await page.locator('[aria-label="Input schema"]').count();
      ladder.steps.push({ id: 'L1-catalogue', form: formBefore });
      if (formBefore) ladder.violations.push('L1: the tool form is already open before a tool is chosen');
      await page.locator('.tool-row').first().click();
      await page.locator('[aria-label="Input schema"]').first().waitFor({ timeout: waitBudget(10_000) });
      ladder.steps.push({ id: 'L1-form-open', form: await page.locator('[aria-label="Input schema"]').count() });
      await page.keyboard.press('Escape');
      await page.waitForFunction(() => !document.querySelector('[aria-label="Input schema"]'), null, { timeout: waitBudget(3_000) })
        .catch(() => {});
      const formAfter = await page.locator('[aria-label="Input schema"]').count();
      ladder.steps.push({ id: 'L1-form-escape', form: formAfter });
      if (formAfter) ladder.violations.push(`L1: the tool form survived Escape (${formAfter})`);
    } catch (error) {
      ladder.error = error instanceof Error ? error.message : String(error);
      ladder.state = await page.evaluate(() => ({
        hash: location.hash,
        surface: document.querySelector('main#main')?.dataset.uiSurface ?? null,
        pickerRows: document.querySelectorAll('.picker li').length,
        text: (document.querySelector('main#main')?.innerText ?? '').trim().slice(0, 240)
      })).catch(() => null);
    } finally {
      // Give the matrix the clean state it boots from: the ladder chose a machine, and a hash-only
      // goto would keep that choice in React state (two "Open DESKTOP-…" doors on Home).
      await chooseAllMachines().catch(() => {});
    }
    firstScreens.push(ladder);
    await writeFirstScreenFacts();
    console.log(`browser-gate: first-screen ladder (report): ${ladder.violations.length} violation(s)${ladder.error ? `, could not finish: ${ladder.error}` : ''}`);
    for (const violation of ladder.violations) console.log(`browser-gate: ladder report: ${violation}`);

    // Boot from the existing Home door so the selected machine and every route's grant are real.
    await page.evaluate(() => localStorage.removeItem('summrise.selected.device'));
    await page.goto(base + '/#home', { waitUntil: 'domcontentloaded' });
    await page.getByRole('button', { name: /^Open DESKTOP-9VH92BJ/ }).click();
    await page.getByRole('button', { name: 'Terminal', exact: true }).click();
    await page.getByRole('button', { name: 'New session', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('.term-host:not([hidden]) .xterm-rows')?.textContent.includes('Fixture terminal / 终端夹具'), null, { timeout: waitBudget(10_000) });
    for (const width of [390, 1280, 1440]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      for (const entry of surfaces) {
        await openSurface(entry);
        await collectRenderedAcceptance(`${entry.name}-${width}`, entry.surface, entry.density);
        await recordFirstScreen(`${entry.name}-${width}`, entry.surface, width);
        if (entry.name === 'activity') await inspectActivity(`activity-evidence-${width}`);
        // The terminal's tab strip is the workspace's main navigation: at 390 the tab, its close,
        // and the session tools are measured as one surface.
        if (entry.name === 'terminal' && width === 390) {
          await assertTouchTargets('.terminal-workspace', 'Phone terminal', { strict: ['.tab-main', '.session-tools'] });
        }
      }
    }
    const selectedWash = [242, 242, 245]; // S5 --accent-soft replaces the pre-S5 terracotta wash
    for (const width of [390, 1280]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await openSurface(scene('activity'));
      await page.locator('.timeline-row button.timeline-line').filter({ hasText: LIVE_CLIENT_TEXT }).click();
      const activityInspector = page.locator('.activity-inspector:not(.is-empty)');
      await activityInspector.getByRole('button', { name: 'Manage', exact: true }).click();
      // Manage is the registry's destination: the focused record is on Access, which owns the list.
      const managedToken = '.access-page .token-table .token-row.is-managed';
      await page.locator(managedToken).getByRole('button', { name: /gate-laptop/ }).waitFor({ state: 'visible' });
      // The measured region is the list, not the page: the helper focuses its first control and
      // scrolls it into view, and the page's Connect button would scroll the token row away at 390.
      await collectRenderedAcceptance(`managed-token-facts-${width}`, 'access', 'overview', {
        selector: '.access-page .token-list', requiredText: { selector: `${managedToken} .token-facts`, count: 1, background: selectedWash }
      });

      await openSurface(scene('tools'));
      await page.locator('.memory-open').click();
      const selectedMemory = '.memory-entry-selected';
      await page.locator(`${selectedMemory} .memory-meta`).waitFor({ state: 'visible' });
      await collectRenderedAcceptance(`memory-selected-metadata-${width}`, 'tools', 'overview', {
        selector: selectedMemory, requiredText: { selector: '.memory-meta', count: 1, background: selectedWash }
      });
    }
    await page.setViewportSize({ width: 390, height: 844 });
    await openSurface(scene('runs'));
    await page.getByRole('button', { name: 'echo hello', exact: true }).click();
    const selectedRun = '.runs-row-active';
    await page.locator(selectedRun).getByRole('button', { name: 'echo hello', exact: true, expanded: true }).waitFor({ state: 'visible' });
    await page.locator(selectedRun).evaluate((row) => row.scrollIntoView({ block: 'center', behavior: 'instant' }));
    await collectRenderedAcceptance('runs-selected-card-labels-390', 'runs', 'workspace', {
      selector: selectedRun, requiredText: { selector: '.runs-fact-label, .runs-started .hint', count: 5, background: selectedWash }
    });
    // Boundary checks exercise the rail/tab/sheet layout, without replaying the business legs.
    for (const width of [639, 640, 767, 768, 1100, 1101]) {
      await page.setViewportSize({ width, height: 960 });
      for (const entry of [scene('home'), scene('terminal'), scene('machine')]) {
        await openSurface(entry);
        await collectRenderedAcceptance(`${entry.name}-${width}`, entry.surface, entry.density);
        if (entry.name === 'activity') await inspectActivity(`activity-evidence-${width}`);
      }
      await page.getByRole('button', { name: 'Connect a client', exact: true }).click();
      await page.getByRole('dialog', { name: 'Connect a client' }).waitFor({ timeout: waitBudget(10_000) });
      await collectRenderedAcceptance(`connect-${width}`, 'machine', 'overview', { overlay: true });
      await page.keyboard.press('Escape');
      await page.getByRole('dialog').waitFor({ state: 'detached', timeout: waitBudget(5_000) });
    }
    // The machine menu's own widths, for the two zero-width guards below.
    const topbarWidths = () => page.evaluate(() => {
      const width = (selector) => {
        const node = document.querySelector(selector);
        return node === null ? null : Math.round(node.getBoundingClientRect().width * 100) / 100;
      };
      return {
        label: width('.machine-menu-label'),
        version: width('.machine-menu-version'),
        narrowQuery: matchMedia('(max-width: 720px)').matches
      };
    });
    // **THE FAITHFUL 200% ZOOM.** A real 720 px CSS viewport is what a 1440 px window at 200%
    // browser zoom lays out, media queries included - unlike the `style.zoom` simulation below,
    // which doubles every length without narrowing the containing block. Both the machine label
    // and the build must keep a painted width here.
    await page.setViewportSize({ width: 720, height: 960 });
    await openSurface(scene('home'));
    const topbar720 = await topbarWidths();
    if (!(topbar720.label > 0)) throw new Error(`720 px viewport: .machine-menu-label is zero-width ${JSON.stringify(topbar720)}`);
    if (!(topbar720.version > 0)) throw new Error(`720 px viewport: .machine-menu-version is zero-width ${JSON.stringify(topbar720)}`);
    // The leg exists to exercise the narrow topbar (the 720 px rule hides the chip's notify
    // toggle); if the media query stops matching it would silently measure the wide one.
    if (!topbar720.narrowQuery) throw new Error('the 720 px leg no longer exercises the narrow topbar');
    step(`at 720 px (a 200% zoom's CSS viewport) the machine label is ${topbar720.label} px and the build ${topbar720.version} px wide (the 720 px rule matched: ${topbar720.narrowQuery})`);
    // Media is set before composing each scene. CSS zoom is a layout simulation, not native browser zoom/AT.
    for (const mode of ['forced-colors', 'css-zoom-200-layout-simulation']) {
      await page.setViewportSize({ width: 1440, height: 960 });
      await page.emulateMedia({ forcedColors: mode === 'forced-colors' ? 'active' : 'none' });
      await page.evaluate((mode) => { document.documentElement.style.zoom = mode === 'forced-colors' ? '1' : '2'; }, mode);
      for (const entry of surfaces) {
        await openSurface(entry);
        await collectRenderedAcceptance(`${entry.name}-${mode}`, entry.surface, entry.density, { forcedColors: mode === 'forced-colors', cssZoom: mode === 'forced-colors' ? 1 : 2 });
        if (entry.name === 'activity') await inspectActivity(`activity-evidence-${mode}`, { forcedColors: mode === 'forced-colors', cssZoom: mode === 'forced-colors' ? 1 : 2 });
      }
      // **THE BUILD SURVIVES THE DOUBLED LAYOUT; THE LABEL IS MEASURED, NOT CALLED HEALTHY.** The
      // zero-width guard from the 390 leg applies here to the build. The machine label is 0 px in
      // this leg, and that is the simulation's own artifact: `style.zoom` doubles every length
      // while the containing block keeps the real viewport width, and the media queries keep
      // matching it too (measured: matchMedia('(max-width: 720px)') is false), so the desktop
      // topbar is over-subscribed and the label is the only shrinkable item. Asserting it > 0
      // here would encode a layout the design never aims for; a real narrow viewport is covered
      // by the 390 leg.
      if (mode === 'css-zoom-200-layout-simulation') {
        const topbar = await topbarWidths();
        if (!(topbar.version > 0)) throw new Error(`css zoom 200: .machine-menu-version is zero-width ${JSON.stringify(topbar)}`);
        step(`css zoom 200: build ${topbar.version} px wide; machine label ${topbar.label} px (the 720 px rule matched: ${topbar.narrowQuery})`);
      }
      await page.getByRole('button', { name: 'Connect a client', exact: true }).click();
      await page.getByRole('dialog', { name: 'Connect a client' }).waitFor({ timeout: waitBudget(10_000) });
      await collectRenderedAcceptance(`connect-${mode}`, 'machine', 'overview', { overlay: true, forcedColors: mode === 'forced-colors', cssZoom: mode === 'forced-colors' ? 1 : 2 });
      await page.keyboard.press('Escape');
      await page.getByRole('dialog').waitFor({ state: 'detached', timeout: waitBudget(5_000) });
      await page.evaluate(() => { document.documentElement.style.zoom = '1'; });
      await page.emulateMedia({ forcedColors: 'none' });
    }
    for (const width of [390, 1280, 1440]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await openSurface(scene('machine'));
      const account = page.locator('.account > summary');
      await account.focus();
      await page.keyboard.press('Enter');
      await page.locator('.account[open] .account-pop').waitFor({ state: 'visible' });
      const accountBox = await page.locator('.account-pop').boundingBox(), triggerBox = await account.boundingBox();
      const viewport = page.viewportSize();
      if (!accountBox || !triggerBox || accountBox.x < -1 || accountBox.y < -1 || accountBox.x + accountBox.width > viewport.width + 1 || accountBox.y + accountBox.height > viewport.height + 1 || (width >= 640 && accountBox.y < triggerBox.y + triggerBox.height - 1)) throw new Error(`Account popover is outside its header/viewport at ${width}: ${JSON.stringify(accountBox)}`);
      await collectRenderedAcceptance(`account-${width}`, 'machine', 'overview', { selector: '.account[open]' });
      await page.keyboard.press('Escape');
      if (await page.locator('.account').evaluate((el) => el.open || document.activeElement !== el.querySelector('summary'))) throw new Error('Account Escape lost focus or left the menu open');
      await page.getByRole('button', { name: 'Connect a client', exact: true }).click();
      const sheet = page.getByRole('dialog', { name: 'Connect a client' });
      await sheet.waitFor({ timeout: waitBudget(10_000) });
      for (const section of ['Endpoint', 'Clients and tokens']) {
        const sectionTab = sheet.getByRole('tablist', { name: 'Connect sections', exact: true }).getByRole('tab', { name: section, exact: true });
        await sectionTab.click();
        const panelId = await sectionTab.getAttribute('aria-controls');
        if (!panelId || await sectionTab.getAttribute('aria-selected') !== 'true') throw new Error(`Connect ${section} has no selected owned panel`);
        const panel = sheet.locator(`[role="tabpanel"][id=${JSON.stringify(panelId)}]`);
        await panel.waitFor({ state: 'visible' });
        if (section === 'Clients and tokens') {
          const clientTab = panel.getByRole('tablist', { name: 'Client', exact: true }).getByRole('tab', { selected: true });
          const clientPanelId = await clientTab.getAttribute('aria-controls');
          if (!clientPanelId) throw new Error('Selected Connect client has no owned panel');
          const clientPanel = panel.locator(`[role="tabpanel"][id=${JSON.stringify(clientPanelId)}]`);
          await clientPanel.waitFor({ state: 'visible' });
          await clientPanel.locator('pre.code').waitFor({ state: 'visible' });
        }
        await collectRenderedAcceptance(`connect-${section.toLowerCase()}-${width}`, 'machine', 'overview', { overlay: true });
        if (section === 'Endpoint') {
          const disclosure = sheet.locator('.connect-config > summary');
          const details = sheet.locator('.connect-config');
          const close = sheet.getByRole('button', { name: 'Close', exact: true });
          await sheet.getByRole('button', { name: 'Copy', exact: true }).focus();
          await page.keyboard.press('Tab');
          if (!await disclosure.evaluate((el) => el === document.activeElement)) throw new Error('Endpoint Tab from Copy skipped the native disclosure');
          await page.keyboard.press('Space');
          if (!await details.evaluate((el) => el.open)) throw new Error('Endpoint Space did not expand the native disclosure');
          await page.keyboard.press('Space');
          if (await details.evaluate((el) => el.open)) throw new Error('Endpoint Space did not collapse the native disclosure');
          await page.keyboard.press('Enter');
          if (!await details.evaluate((el) => el.open)) throw new Error('Endpoint Enter did not expand the native disclosure');
          await page.keyboard.press('Tab');
          if (!await close.evaluate((el) => el === document.activeElement)) throw new Error('Endpoint last Tab did not wrap to Close');
          await page.keyboard.press('Shift+Tab');
          if (!await disclosure.evaluate((el) => el === document.activeElement)) throw new Error('Endpoint Shift+Tab from Close skipped the native disclosure');
          await page.keyboard.press('Shift+Tab');
          if (!await sheet.getByRole('button', { name: 'Copy', exact: true }).evaluate((el) => el === document.activeElement)) throw new Error('Endpoint reverse navigation lost Copy');
        }

      }
      await sheet.getByLabel('Name', { exact: true }).fill(LONG_UNICODE.slice(0, 80));
      const tokenForm = sheet.locator('section.token-create');
      if (await tokenForm.count() !== 1) throw new Error(`connect-token-form-${width}: expected one owned token-create section`);
      await tokenForm.evaluate((form) => form.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' }));
      const tokenFormClip = await tokenForm.evaluate((form) => {
        const body = form.closest('.sheet-body');
        if (!body) throw new Error('Token-create section has no owned sheet-body');
        const rect = body.getBoundingClientRect(), cs = getComputedStyle(body);
        let zoom = 1;
        for (let node = body; node; node = node.parentElement) {
          const value = getComputedStyle(node).zoom;
          const scale = value === 'normal' ? 1 : Number(value);
          if (!Number.isFinite(scale) || scale <= 0) throw new Error('Token form sheet-body has invalid effective zoom');
          zoom *= scale;
        }
        const paddingBox = { left: rect.left + parseFloat(cs.borderLeftWidth) * zoom,
          top: rect.top + parseFloat(cs.borderTopWidth) * zoom,
          right: rect.right - parseFloat(cs.borderRightWidth) * zoom,
          bottom: rect.bottom - parseFloat(cs.borderBottomWidth) * zoom };
        if (!Number.isFinite(zoom) || Object.values(paddingBox).some((value) => !Number.isFinite(value))) throw new Error('Token form sheet-body has nonfinite padding-box bounds');
        return { left: Math.max(0, paddingBox.left), top: Math.max(0, paddingBox.top),
          right: Math.min(innerWidth, paddingBox.right), bottom: Math.min(innerHeight, paddingBox.bottom) };
      });
      if (Object.values(tokenFormClip).some((value) => !Number.isFinite(value)) || tokenFormClip.right <= tokenFormClip.left || tokenFormClip.bottom <= tokenFormClip.top) {
        throw new Error(`connect-token-form-${width}: invalid sheet-body/viewport intersection ${JSON.stringify(tokenFormClip)}`);
      }
      for (const [target, locator] of [
        ['section', tokenForm], ['Name', tokenForm.getByLabel('Name', { exact: true })],
        ['Expires', tokenForm.getByLabel('Expires', { exact: true })],
        ['Create', tokenForm.getByRole('button', { name: 'Create token', exact: true })]
      ]) {
        if (await locator.count() !== 1) throw new Error(`connect-token-form-${width}: expected one owned ${target} target`);
        const rect = await locator.boundingBox();
        if (!rect || Object.values(rect).some((value) => !Number.isFinite(value)) || rect.width <= 0 || rect.height <= 0 ||
          rect.x - 2 < tokenFormClip.left || rect.y - 2 < tokenFormClip.top ||
          rect.x + rect.width + 2 > tokenFormClip.right || rect.y + rect.height + 2 > tokenFormClip.bottom) {
          throw new Error(`connect-token-form-${width}: ${target} lacks complete 2px-guarded bounds ${JSON.stringify({ rect, clip: tokenFormClip })}`);
        }
      }
      await collectRenderedAcceptance(`connect-token-form-${width}`, 'machine', 'overview', { overlay: true });
      // Arrow keys must move the selected tab, not merely the focus ring.
      await sheet.getByRole('tab', { name: 'Clients and tokens', exact: true }).focus();
      await page.keyboard.press('Home');
      if (await sheet.getByRole('tab', { name: 'Endpoint', exact: true }).getAttribute('aria-selected') !== 'true') throw new Error('Connect Home did not activate Endpoint');
      // r48 AX4 (flag-gated, first width only): dialog modal + Endpoint selected in one snapshot.
      if (ax && width === 390) {
        const { pruned } = await ax.snapshot('ax:connect-sheet-tabs', 'connect-sheet-tabs.ax.jsonl');
        const dialogs = axFind(pruned, { role: 'dialog' });
        if (dialogs.filter((d) => d.props.modal === true).length !== 1) throw new Error(`ax:connect-sheet-tabs expected exactly 1 modal dialog, got ${JSON.stringify(dialogs.map((d) => [d.name, d.props]))}`);
        const ep = axFind(pruned, { role: 'tab', name: 'Endpoint' });
        if (ep.length !== 1 || ep[0].props.selected !== true) throw new Error(`ax:connect-sheet-tabs expected tab 'Endpoint' selected=true after Home, got ${JSON.stringify(ep.map((n) => n.props))}`);
      }
      await page.keyboard.press('ArrowRight');
      if (await sheet.getByRole('tab', { name: 'Clients and tokens', exact: true }).getAttribute('aria-selected') !== 'true') throw new Error('Connect ArrowRight did not activate Clients and tokens');
      // r48 AX4 (flag-gated, first width only): ArrowRight selection + focus in one snapshot.
      if (ax && width === 390) {
        const { pruned } = await ax.snapshot('ax:connect-sheet-tabs', 'connect-sheet-tabs.ax.jsonl');
        const clients = axFind(pruned, { role: 'tab', name: 'Clients and tokens' });
        const endpoint = axFind(pruned, { role: 'tab', name: 'Endpoint' });
        const focused = axFocused(pruned);
        if (clients.length !== 1 || clients[0].props.selected !== true) throw new Error(`ax:connect-sheet-tabs expected tab 'Clients and tokens' selected=true, got ${JSON.stringify(clients.map((n) => n.props))}`);
        if (endpoint.length !== 1 || endpoint[0].props.selected === true) throw new Error('ax:connect-sheet-tabs tab Endpoint still selected after ArrowRight');
        if (!focused || focused.role !== 'tab' || focused.name !== 'Clients and tokens') throw new Error(`ax:connect-sheet-tabs expected focus on tab 'Clients and tokens', got ${focused ? `${focused.role} '${focused.name}'` : 'none'}`);
        step('ax:connect-sheet-tabs');
      }
      await page.keyboard.press('Escape');
      await sheet.waitFor({ state: 'detached' });
      if (!await page.getByRole('button', { name: 'Connect a client', exact: true }).evaluate((el) => el === document.activeElement)) throw new Error('Connect did not restore its trigger');
      // The token actions are Access's, so their confirmation is measured on that destination:
      // the sheet never stacks a modal over itself.
      await page.evaluate(() => { location.hash = '#access'; });
      await page.locator('main[data-ui-surface="access"]').waitFor({ timeout: waitBudget(10_000) });
      const tokenRow = page.locator('.access-page .token-row').first();
      await tokenRow.waitFor({ state: 'visible' });
      for (const action of ['Rotate', 'Revoke']) {
        await tokenRow.getByRole('button', { name: action, exact: true }).click();
        const modal = page.getByRole('dialog', { name: new RegExp(`^${action} "gate-laptop"`) });
        await modal.waitFor({ state: 'visible' });
        await collectRenderedAcceptance(`token-${action.toLowerCase()}-${width}`, 'access', 'overview', { overlay: true });
        await modal.getByRole('button', { name: 'Cancel', exact: true }).click();
        await modal.waitFor({ state: 'detached' });
        await page.waitForFunction(() => {
          const access = document.querySelector('.access-page');
          return !document.querySelector('.modal[role="dialog"]') && access && !access.closest('[inert], [aria-hidden="true"]') && access.contains(document.activeElement);
        }, null, { timeout: waitBudget(10_000) });
      }
      await openSurface(scene('files'));
      await page.locator('#files-editor').fill(LONG_UNICODE + '\nDraft / 未保存。');
      await page.locator('.files-viewer').getByRole('button', { name: 'Close', exact: true }).click();
      const discard = page.getByRole('dialog', { name: 'Discard unsaved changes?' });
      await discard.waitFor({ state: 'visible' });
      if (!await discard.getByRole('button', { name: 'Cancel', exact: true }).evaluate((el) => el === document.activeElement)) throw new Error('Discard does not focus Cancel first');
      // r48 AX5 (flag-gated, first width only): Discard dialog, focused Cancel, inert trigger prune.
      if (ax && width === 390) {
        const { all, pruned } = await ax.snapshot('ax:discard-dialog-focus', 'discard-dialog.ax.jsonl');
        const dlg = axFind(pruned, { role: 'dialog', name: 'Discard unsaved changes?' });
        if (dlg.length !== 1) throw new Error(`ax:discard-dialog-focus expected dialog 'Discard unsaved changes?', got ${dlg.length}`);
        const cancel = axDescendants(all, dlg[0]).find((n) => n.role === 'button' && n.name === 'Cancel');
        if (!cancel || cancel.props.focused !== true) throw new Error(`ax:discard-dialog-focus expected descendant button 'Cancel' focused=true, got ${cancel ? JSON.stringify(cancel.props) : 'absent'}`);
        const trigPruned = axFind(pruned, { role: 'button', name: 'Connect a client' });
        const trigAll = axFind(all, { role: 'button', name: 'Connect a client' });
        const inertOk = trigAll.length === 0 || trigAll.every((n) => n.ignored && n.ignoredReasons.some((r) => String(r).includes('inert')));
        if (trigPruned.length !== 0 || !inertOk) throw new Error(`ax:discard-dialog-focus expected trigger 'Connect a client' inert-pruned, pruned=${trigPruned.length} all=${JSON.stringify(trigAll.map((n) => [n.ignored, n.ignoredReasons]))}`);
        step('ax:discard-dialog-focus');
      }
      await collectRenderedAcceptance(`files-discard-${width}`, 'files', 'workspace', { overlay: true });
      await discard.getByRole('button', { name: 'Cancel', exact: true }).click();
      if (await page.locator('#files-editor').inputValue() !== LONG_UNICODE + '\nDraft / 未保存。') throw new Error('Cancel lost the file draft');
      await openSurface(scene('tools'));
      await page.getByLabel("Search the machine's memory").fill('no-matching-memory');
      await page.getByRole('button', { name: 'Search', exact: true }).click();
      await page.getByText('Nothing matches “no-matching-memory”.', { exact: true }).waitFor({ state: 'visible' });
      await collectRenderedAcceptance(`memory-empty-${width}`, 'tools', 'overview');
      await page.getByRole('button', { name: 'Clear the search' }).click();
      await page.locator('.memory-entry').waitFor({ state: 'visible' });
      state.memoryRefused = true;
      await page.getByRole('button', { name: 'Search', exact: true }).click();
      // The page states the failure and its next step; the device's own words stay evidence in
      // the notice's title (copy-errors-3), so the raw sentence must not be the visible line.
      const memoryRefusal = page.locator('.notice').filter({ hasText: 'The memory list could not be read. Retry, or check that the machine is online.' });
      await memoryRefusal.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
      const memoryCause = await memoryRefusal.getAttribute('title');
      if (memoryCause !== 'The fixture refused this memory read.') {
        throw new Error(`the memory refusal's cause was ${JSON.stringify(memoryCause)}`);
      }
      await collectRenderedAcceptance(`memory-refused-${width}`, 'tools', 'overview');
      state.memoryRefused = false;
      await page.getByRole('button', { name: 'Retry', exact: true }).click();
      await page.locator('.memory-entry').waitFor({ state: 'visible' });
    }
    // The remaining existing focused jobs, without invoking their destructive actions.
    await page.setViewportSize({ width: 1280, height: 960 });
    await openSurface(scene('terminal'));
    // An external hash/tray route can leave a terminal draft open; the hidden mounted workspace
    // must release its dialog's page isolation without resetting the draft or xterm instance.
    const retainedXterm = await page.locator('.term-host:not([hidden]) .xterm').elementHandle();
    if (!retainedXterm) throw new Error('No active xterm before the hidden-dialog roundtrip');
    const beforeDraft = { created: state.created, ...(await page.evaluate(() => ({ hash: location.hash, bodyOverflow: document.body.style.overflow }))) };
    try {
      // The draft dialog's entry: New session would open a shell instead of a form to keep.
      await page.getByLabel('Session tools').click();
      await page.getByRole('button', { name: 'Connect…', exact: true }).click();
      const draftDialog = page.getByRole('dialog', { name: 'New terminal session', exact: true });
      await draftDialog.getByLabel('Kind', { exact: true }).selectOption('ssh');
      await draftDialog.getByLabel('Host', { exact: true }).fill('retained-draft.example.test');
      await page.evaluate(() => { location.hash = '#home'; });
      await page.locator('main[data-ui-surface="home"]').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
      await page.waitForFunction((overflow) => document.querySelectorAll('[role="dialog"]').length === 0 && document.body.style.overflow === overflow &&
        [...document.querySelectorAll('.topbar, nav.rail, main#main')].every((el) => !el.closest('[inert], [aria-hidden="true"]')),
        beforeDraft.bodyOverflow, { timeout: waitBudget(10_000) });
      const homeMenu = page.locator('.account > summary');
      await homeMenu.click();
      if (!await homeMenu.evaluate((el) => el.parentElement.open)) throw new Error('Home is not interactive after hiding a terminal dialog');
      await homeMenu.click();
      await collectRenderedAcceptance('terminal-draft-hidden-home-1280', 'home', 'overview');
      await page.evaluate((hash) => { location.hash = hash; }, beforeDraft.hash);
      await page.locator('main[data-ui-surface="terminal"]').waitFor({ state: 'visible', timeout: waitBudget(10_000) });
      await draftDialog.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
      if (await draftDialog.getByLabel('Host', { exact: true }).inputValue() !== 'retained-draft.example.test') throw new Error('External hash routing lost the terminal connection draft');
      if (!await page.evaluate((node) => node.isConnected && document.querySelector('.term-host:not([hidden]) .xterm') === node, retainedXterm)) throw new Error('External hash routing remounted the terminal');
      await collectRenderedAcceptance('terminal-draft-return-1280', 'terminal', 'workspace', { overlay: true });
      for (const destination of ['machines', 'access']) {
        await page.evaluate((value) => { location.hash = value; }, scene(destination).hash);
        await page.locator(`main[data-ui-surface="${destination}"]`).waitFor({ state: 'visible', timeout: waitBudget(10_000) });
        await page.waitForFunction((overflow) => document.querySelectorAll('[role="dialog"]').length === 0 && document.body.style.overflow === overflow && [...document.querySelectorAll('.topbar, nav.rail, main#main')].every((el) => !el.closest('[inert], [aria-hidden="true"]')), beforeDraft.bodyOverflow, { timeout: waitBudget(10_000) });
        await page.locator(scene(destination).ready).first().waitFor({ state: 'visible', timeout: waitBudget(10_000) });
        if (destination === 'machines') {
          const all = page.getByRole('group', { name: 'Machine status', exact: true }).getByRole('button', { name: 'All', exact: true });
          await all.click();
          if (await all.getAttribute('aria-pressed') !== 'true') throw new Error('Machines is not interactive after hiding a terminal draft');
        } else {
          // The page's own verb proves it is interactive: it opens the Connect sheet, and Escape
          // closes it without leaving a dialog or a body lock.
          await page.getByRole('button', { name: 'Connect a client', exact: true }).first().click();
          const connectDialog = page.getByRole('dialog', { name: 'Connect a client' });
          await connectDialog.waitFor({ timeout: waitBudget(10_000) });
          // Escape closes only the dialog that OWNS the modal stack (Sheet reads its top role
          // through state, and `aria-modal="true"` is the page's own signal that it has taken
          // it). Pressing Escape on first paint raced that render and was ignored; the sheet
          // then stayed open for the full wait. Wait for the page to say the sheet is top.
          await page.locator('.sheet[role="dialog"][aria-modal="true"]').waitFor({ timeout: waitBudget(10_000) });
          await page.keyboard.press('Escape');
          await connectDialog.waitFor({ state: 'detached' });
        }
        await collectRenderedAcceptance(`terminal-draft-hidden-${destination}-1280`, destination, 'overview');
        await page.evaluate((value) => { location.hash = value; }, beforeDraft.hash);
        await draftDialog.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
        if (await draftDialog.getByLabel('Host', { exact: true }).inputValue() !== 'retained-draft.example.test' || state.created !== beforeDraft.created) throw new Error(`${destination} routing lost a draft or created a terminal`);
        if (!await page.evaluate((node) => node.isConnected && document.querySelector('.term-host:not([hidden]) .xterm') === node, retainedXterm)) throw new Error(`${destination} routing remounted xterm`);
      }

      await draftDialog.getByRole('button', { name: 'Cancel', exact: true }).click();
      await draftDialog.waitFor({ state: 'detached' });
      if (state.created !== beforeDraft.created) throw new Error('Opening/routing/canceling the terminal draft allocated a fixture session');
      step('an external Home hash releases the hidden terminal dialog/body lock; returning restores its draft and the same xterm without creating a session');
    } finally {
      await retainedXterm.dispose();
    }
    await page.getByRole('button', { name: 'New session', exact: true }).click();
    // The kind chooser lives in the connect form; New session itself is the default pty.
    await page.locator('.session-menu > summary').click();
    await page.locator('.session-menu').getByRole('button', { name: 'Connect…', exact: true }).click();
    for (const kind of ['pty', 'ssh', 'serial']) {
      await page.getByLabel('Kind', { exact: true }).selectOption(kind);
      await collectRenderedAcceptance(`terminal-new-${kind}-1280`, 'terminal', 'workspace', { overlay: true });
    }
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    for (const [button, title, key] of [
      [/^Rename tab$/, 'Rename tab', 'rename'],
      [/^Save a preset$/, 'Save a terminal preset', 'preset'],
      [/^Sessions(?: \(\d+\))?$/, 'Sessions on this machine', 'sessions']
    ]) {
      await page.locator('.session-menu > summary').click();
      await page.locator('.session-menu').getByRole('button', { name: button }).click();
      const dialog = page.getByRole('dialog', { name: title, exact: true });
      await dialog.waitFor({ state: 'visible' });
      if (key === 'sessions') {
        // **THE PAGE'S HIDDEN WORK SESSION IS LISTED BY THE DEVICE, NEVER BY THE PAGE.** The fixture
        // answered `terminal.list` with its row; the Sessions dialog and the tabs must not draw it.
        if (work.listed === 0 || work.sessions.size === 0) {
          throw new Error('the hidden work session was never listed by the fixture, so the filter was not exercised');
        }
        const visible = await dialog.innerText();
        const tabSessions = await page.locator('.tab-main .tab-session').evaluateAll((nodes) =>
          nodes.map((node) => node.getAttribute('title') ?? '')
        );
        const goals = await page.locator('.session-card-goal-text').allTextContents();
        for (const [hiddenId, entry] of work.sessions) {
          if (visible.includes(hiddenId) || visible.includes(entry.goal)) {
            throw new Error(`the Sessions dialog exposed the page's hidden work session ${hiddenId}`);
          }
          if (tabSessions.includes(hiddenId)) {
            throw new Error(`a terminal tab attached to the page's hidden work session ${hiddenId}`);
          }
          if (goals.some((goal) => goal.includes(entry.goal))) {
            throw new Error(`the session card rendered the hidden work session's goal for ${hiddenId}`);
          }
        }
        step('the hidden work session is listed by the device yet absent from tabs, the card and Sessions');
      }
      await collectRenderedAcceptance(`terminal-${key}-1280`, 'terminal', 'workspace', { overlay: true });
      await page.keyboard.press('Escape');
      await page.getByRole('dialog').waitFor({ state: 'detached' });
    }
    await page.locator('.tabbar').getByRole('button', { name: /^Close / }).first().click();
    await page.getByRole('dialog', { name: /^Close / }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('terminal-close-1280', 'terminal', 'workspace', { overlay: true });
    await page.getByRole('dialog', { name: /^Close / }).getByRole('button', { name: 'Cancel', exact: true }).click();
    await openSurface(scene('tools'));
    await page.getByRole('button', { name: 'Add plugin', exact: true }).first().click();
    await page.getByRole('dialog', { name: 'Add plugin', exact: true }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('plugin-add-1280', 'tools', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    await page.locator('.plugin-actions summary').click();
    await page.locator('.plugin-actions').getByRole('button', { name: 'Logs', exact: true }).click();
    await page.locator('.plugin-logs pre').getByText(LONG_UNICODE, { exact: true }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('plugin-logs-1280', 'tools', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    await page.locator('.plugin-actions').getByRole('button', { name: 'Remove', exact: true }).click();
    await page.getByRole('dialog', { name: 'Remove Hello?' }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('plugin-remove-1280', 'tools', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    await page.locator('.tool-row').first().click();
    await page.getByRole('region', { name: 'Input schema' }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('tool-schema-1280', 'tools', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    await openSurface(scene('machine'));
    await page.getByText('Watch a host and port', { exact: true }).click();
    await page.getByLabel('Host to watch', { exact: true }).fill('service-with-a-long-name.example.test');
    await page.getByLabel('Port to watch', { exact: true }).fill('19000');
    await collectRenderedAcceptance('service-form-1280', 'machine', 'overview');
    await page.locator('.service-row').getByRole('button', { name: 'Stop watching', exact: true }).click();
    await page.locator('.service-confirm').waitFor({ state: 'visible' });
    await collectRenderedAcceptance('service-stop-confirm-1280', 'machine', 'overview');
    await page.locator('.service-confirm').getByRole('button', { name: 'Keep watching', exact: true }).click();
    await page.getByRole('button', { name: 'Restart app', exact: true }).click();
    await page.getByRole('dialog', { name: 'Restart the Summrise app?' }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('machine-restart-1280', 'machine', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    await page.getByLabel('Actions for PID 4242 (nginx.exe)', { exact: true }).click();
    await page.getByRole('button', { name: 'Kill PID 4242', exact: true }).click();
    await page.getByRole('dialog', { name: 'Kill PID 4242 (nginx.exe)?' }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('machine-kill-1280', 'machine', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    await openSurface(scene('machines'));
    const managed = page.locator('.fleet-row').filter({ has: page.getByRole('button', { name: /^Open DESKTOP-9VH92BJ/ }) });
    await managed.locator('.row-menu > summary').click();
    await managed.getByRole('button', { name: 'Rename', exact: true }).click();
    await page.getByRole('dialog', { name: 'Rename DESKTOP-9VH92BJ', exact: true }).waitFor({ state: 'visible' });
    await page.getByLabel('Name', { exact: true }).fill(LONG_UNICODE);
    await collectRenderedAcceptance('machine-rename-1280', 'machines', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    await managed.getByRole('button', { name: 'Remove', exact: true }).click();
    await page.getByRole('dialog', { name: 'Remove DESKTOP-9VH92BJ?', exact: true }).waitFor({ state: 'visible' });
    await collectRenderedAcceptance('machine-remove-1280', 'machines', 'overview', { overlay: true });
    await page.keyboard.press('Escape');
    await page.getByRole('dialog').waitFor({ state: 'detached' });
    // Native popover bounds at the tablet boundary, and a genuinely scrollable phone machine picker.
    for (const width of [640, 768, 1440, 390]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await openSurface(scene('home'));
      const accountTrigger = page.locator('.account > summary');
      await accountTrigger.click();
      const box = await page.locator('.account-pop').boundingBox(), trigger = await accountTrigger.boundingBox();
      if (!box || !trigger || box.x < -1 || box.y < trigger.y + trigger.height - 1 || box.x + box.width > width + 1 || box.y + box.height > (width === 390 ? 844 : 960) + 1) throw new Error(`Account popover does not open below its native trigger within ${width}`);
      if (width === 390) await assertTouchTargets('.account-pop', 'Phone account menu');
      await page.keyboard.press('Escape');
      if (!await accountTrigger.evaluate((node) => node === document.activeElement)) throw new Error('Account close lost native trigger focus');
    }
    await openSurface(scene('home'));
    const navTrigger = page.getByRole('button', { name: 'Navigation', exact: true });
    for (const method of ['Close', 'Escape', 'backdrop', 'current-route']) {
      await navTrigger.click();
      await page.waitForFunction(() => {
        const nav = document.querySelector('.workspace-sidebar'), trigger = document.querySelector('.workspace-nav-toggle');
        return trigger?.getAttribute('aria-expanded') === 'true' && document.querySelector('.topbar')?.inert === true && nav?.contains(document.activeElement);
      }, null, { timeout: waitBudget(10_000) });
      await collectRenderedAcceptance(`navigation-${method}-390`, 'home', 'overview', { selector: '.workspace-sidebar:not([hidden])' });
      // The drawer is a touch surface too: its destinations and the close button are measured
      // while it is genuinely open, not while it is translated off-screen.
      if (method === 'Close') await assertTouchTargets('.workspace-sidebar', 'Phone navigation drawer');
      if (method === 'Close') await page.locator('.workspace-nav-close').click();
      else if (method === 'Escape') await page.keyboard.press('Escape');
      else if (method === 'backdrop') await page.locator('.workspace-nav-backdrop').click({ position: { x: 380, y: 300 } });
      else await page.getByRole('navigation', { name: 'Destinations', exact: true }).getByRole('button', { name: 'Overview', exact: true }).click();
      await page.waitForFunction(() => document.activeElement === document.querySelector('.workspace-nav-toggle') && document.querySelector('.workspace-nav-toggle')?.getAttribute('aria-expanded') === 'false' && document.querySelector('.topbar')?.inert === false, null, { timeout: waitBudget(10_000) });
    }
    a3Fixture.extraFleet = Array.from({ length: 16 }, (_, index) => ({ ...OFFLINE_DEVICE, id: 'a3'.repeat(31) + index.toString(16).padStart(2, '0'), name: `Long menu fixture ${index} / 机器选择器的完整可读名称`, online: false }));
    try {
      await page.reload({ waitUntil: 'domcontentloaded' });
      await page.locator('.machine-work-card').first().waitFor({ timeout: waitBudget(10_000) });
      await Promise.all(a3Fixture.extraFleet.map((device) => page.locator('.machine-work-card').getByRole('heading', { name: device.name, exact: true }).waitFor({ state: 'visible', timeout: waitBudget(10_000) })));
      await page.locator('.machine-menu > summary').click();
      const popup = page.locator('.machine-pop');
      await popup.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
      const bounds = await popup.boundingBox();
      if (!bounds || bounds.x < -1 || bounds.y < -1 || bounds.x + bounds.width > 391 || bounds.y + bounds.height > 845) throw new Error('The phone machine picker leaves the viewport');
      const pickerPopulation = await popup.evaluate((node, fixtureNames) => {
        const names = [...node.querySelectorAll('.machine-pop-name')].map((entry) => entry.textContent.trim());
        return { names: names.length, fixtureNames: names.filter((name) => fixtureNames.includes(name)).length, expectedFixtureNames: fixtureNames.length, scrollHeight: node.scrollHeight, clientHeight: node.clientHeight };
      }, a3Fixture.extraFleet.map((device) => device.name));
      if (!await popup.evaluate((node) => node.scrollHeight > node.clientHeight)) throw new Error(`The long-list fixture did not exercise internal picker scrolling: ${JSON.stringify(pickerPopulation)}`);
      for (const label of ['All machines', 'Add a machine']) {
        const action = popup.getByRole('button', { name: label, exact: true });
        await action.scrollIntoViewIfNeeded(); await action.focus();
        if (!await action.evaluate((node) => { const box = node.getBoundingClientRect(); return node === document.activeElement && box.left >= 0 && box.right <= innerWidth && box.top >= 0 && box.bottom <= innerHeight; })) throw new Error(`Long phone picker action is unreachable: ${label}`);
      }
      await page.keyboard.press('Escape');
    } finally { a3Fixture.extraFleet = []; }
    await page.setViewportSize({ width: 1280, height: 960 });
    await page.goto(base + '/#access', { waitUntil: 'domcontentloaded' });
    const access = page.locator('.access-page');
    await access.getByRole('heading', { name: 'Access', level: 1, exact: true }).waitFor({ timeout: waitBudget(10_000) });
    // The destination owns the registry; its one verb opens the sheet that mints.
    await access.getByRole('button', { name: 'Connect a client', exact: true }).click();
    const quickTokens = page.getByRole('dialog', { name: 'Connect a client', exact: true });
    await quickTokens.waitFor({ timeout: waitBudget(10_000) });
    await quickTokens.getByRole('tab', { name: 'Clients and tokens', exact: true }).click();
    // The mint form renders a beat after the tab switch; read its label association only once
    // its first field exists, so a late mount is a wait and not a short `labels` count.
    await quickTokens.getByLabel('Name', { exact: true }).waitFor({ state: 'visible', timeout: waitBudget(10_000) });
    const association = await page.evaluate(() => {
      const ids = new Map();
      for (const node of document.querySelectorAll('[id]')) ids.set(node.id, (ids.get(node.id) ?? 0) + 1);
      return { duplicates: [...ids].filter(([, count]) => count > 1).map(([id]) => id),
        labels: [...document.querySelectorAll('[role="dialog"] .token-create label[for]')].map((label) => ({ id: label.htmlFor, correct: label.control !== null && label.control.id === label.htmlFor && ids.get(label.htmlFor) === 1 })) };
    });
    if (association.duplicates.length || association.labels.length < 2 || association.labels.some((entry) => !entry.correct)) throw new Error(`Quick-token form has duplicate IDs or invalid label targets: ${JSON.stringify(association)}`);
    for (const label of ['Name', 'Expires']) {
      const control = quickTokens.getByLabel(label, { exact: true });
      const id = await control.getAttribute('id');
      await quickTokens.locator(`label[for=${JSON.stringify(id)}]`).click();
      if (!await control.evaluate((node) => node === document.activeElement)) throw new Error(`Quick-token ${label} label did not focus its own native control`);
    }
    await quickTokens.getByLabel('Name', { exact: true }).fill('a3-quick-scope');
    await quickTokens.getByLabel('Expires', { exact: true }).selectOption(String(90 * 86400));
    await quickTokens.getByRole('button', { name: 'Non-destructive', exact: true }).click();
    await quickTokens.getByLabel('Allow destructive tools', { exact: true }).uncheck();
    await quickTokens.getByRole('button', { name: 'Create token', exact: true }).click();
    const secret = quickTokens.locator('.created-token code.endpoint');
    await secret.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
    const once = await secret.textContent();
    const mintedMetadata = a3Fixture.tokens.at(-1);
    if (Object.hasOwn(a3Fixture.lastMint ?? {}, 'device_ids') || mintedMetadata?.kind !== 'device' || mintedMetadata?.device_id !== DEVICE.id || Object.hasOwn(mintedMetadata ?? {}, 'device_ids') || !once?.startsWith('srm_a3_ui_fixture_') || a3Fixture.lastMint?.expires_in_s !== 90 * 86400 || a3Fixture.lastMint?.device_id !== DEVICE.id || a3Fixture.lastMint?.allow_destructive !== false || !a3Fixture.lastMint?.tools.length || a3Fixture.lastMint.tools.some((tool) => DESTRUCTIVE_TOOLS.has(tool))) throw new Error('Quick-token mint lost expiry/fixed scope/read-only consent');
    // **THE RESULT IS USABLE: one Copy, and it carries the real token, not the template.**
    const createdConfig = await quickTokens.locator('.created-token pre.config').innerText();
    if (createdConfig.includes('<token>') || !createdConfig.includes(once)) throw new Error(`the created configuration is not usable: ${JSON.stringify(createdConfig)}`);
    if (await quickTokens.locator('.created-token').getByRole('button', { name: /^Copy/ }).count() !== 1) throw new Error('the created result does not carry exactly one Copy');
    await quickTokens.getByRole('button', { name: 'Close', exact: true }).click();
    await quickTokens.waitFor({ state: 'detached', timeout: waitBudget(5_000) });
    if (await page.locator('body').innerText().then((text) => text.includes(once))) throw new Error('Closing Connect did not forget its one-time value');
    // The registry behind the sheet refreshes when the sheet closes, so the mint is a row.
    const mintedRow = access.locator('.token-row').filter({ hasText: 'a3-quick-scope' });
    await mintedRow.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
    await mintedRow.locator('.token-disclosure').click();
    const recordId = await mintedRow.locator('.token-disclosure').getAttribute('aria-controls');
    const expiry = page.locator(`.access-page [id=${JSON.stringify(recordId)}]`).locator('dt:text-is("Expires") + dd time');
    if (await expiry.getAttribute('datetime') !== new Date(NOW + 90 * 86400_000).toISOString()) throw new Error('The token registry lost the scoped mint expiry');
    step('A3 native drawer/popovers/long-list actions and dual Access/token labels, expiry, read-only scope and secret-forgetting are exercised');
    if (!rendered.some((check) => check.status.length) || !rendered.some((check) => check.meta.length)) throw new Error('Status or metadata roles were never measured');
    const rolesSeen = new Set(rendered.flatMap((check) => check.roles.map((role) => role.role)));
    for (const role of ['canvas', 'surface', 'ink', 'secondary', 'helper', 'accent', 'border', 'error']) {
      if (!rolesSeen.has(role)) throw new Error(`A3-light role was never measured: ${role}`);
    }
    const matrixFailures = matrixResults.filter((result) => !result.success);
    if (matrixFailures.length) {
      throw new Error(`Rendered UI matrix failed ${matrixFailures.length}/${matrixResults.length} measurements:\n${matrixFailures.map((result) => `${result.label}: ${result.error.message}`).join("\n")}`);
    }

    // **FIXTURES: THE PAINT MEASUREMENT MAY REVEAL ONLY A SCROLLER CAN SHOW.** The same
    // `renderedAcceptance` that produced the 156 matrix results is used here, never a hand-built
    // snapshot. A spacer in the scrollable `main` reproduces the CI fold crop and must PASS after
    // the reveal; an overflow:hidden box or a fixed overlay truly clips the same control and must
    // still FAIL with the clipped-paint diagnostic. The DOM and scroll offsets are restored after
    // each case, so no later leg sees the fixture.
    await page.setViewportSize({ width: 390, height: 844 });
    await openSurface(scene('tools'));
    const clipFixtures = [];
    for (const mode of ['scrollable', 'hidden', 'fixed-overlay']) {
      await page.evaluate((kind) => {
        const input = document.querySelector('#runs-command');
        if (!input) throw new Error('contrast clip fixture has no runs-command control');
        const main = document.querySelector('main#main');
        if (kind === 'scrollable') {
          const spacer = document.createElement('div');
          spacer.id = 'contrast-clip-fixture';
          spacer.style.height = '26px';
          document.querySelector('.device-page')?.prepend(spacer);
          main.scrollTop = 0;
        } else {
          // The fixture is about CLIPPING, not about the fold: the contrast census skips a control
          // that is not fully on screen. The page grew above the run form (the Device purpose line
          // and status), so scroll just enough to lift the control 80 px above the bottom edge -
          // the focused first control stays visible, and the wrapper's clip is what the leg proves.
          const before = input.getBoundingClientRect();
          const overflow = before.bottom - (innerHeight - 80);
          if (overflow > 0) {
            let scroller = null;
            for (let parent = input.parentElement; parent; parent = parent.parentElement) {
              const style = getComputedStyle(parent);
              if (['auto', 'scroll'].includes(style.overflowY) && parent.scrollHeight > parent.clientHeight) { scroller = parent; break; }
            }
            if (scroller) scroller.scrollTop += overflow;
            else window.scrollBy(0, overflow);
          }
          const rect = input.getBoundingClientRect();
          const wrapper = document.createElement('div');
          wrapper.id = 'contrast-clip-fixture';
          // The fixed overlay sits exactly where the control was: only the real clip changes,
          // not the control's geometry or its shadow context.
          wrapper.style.cssText = kind === 'hidden'
            ? 'overflow:hidden;height:20px'
            : `position:fixed;left:${rect.left}px;top:${rect.top}px;width:${rect.width}px;height:20px;overflow:hidden;z-index:99`;
          input.replaceWith(wrapper);
          wrapper.append(input);
        }
      }, mode);
      let failure = null;
      try {
        await renderedAcceptance(`contrast-clip-${mode}-390`, 'tools', 'overview');
      } catch (error) {
        failure = error instanceof Error ? error.message : String(error);
      }
      const shouldFail = mode !== 'scrollable';
      if (shouldFail !== !!failure) {
        throw new Error(`contrast clip fixture ${mode}: expected ${shouldFail ? 'failure' : 'pass'}, got ${JSON.stringify(failure)}`);
      }
      if (shouldFail && !failure.includes('clipped control paint region')) {
        throw new Error(`contrast clip fixture ${mode}: wrong failure ${JSON.stringify(failure)}`);
      }
      clipFixtures.push({ mode, pass: !shouldFail, failure });
      step(`contrast clip fixture ${mode}: ${shouldFail ? `still fails (${failure.slice(0, 64)}…)` : 'passes after the scroller reveals the control'}`);
      await page.evaluate(() => {
        const marker = document.getElementById('contrast-clip-fixture');
        const input = document.querySelector('#runs-command');
        if (marker) {
          if (input?.parentElement === marker) marker.replaceWith(input);
          else marker.remove();
        }
        const main = document.querySelector('main#main');
        if (main) main.scrollTop = 0;
      });
    }
    await writeFile(path.join(OUT, 'contrast-clip-fixtures.json'), JSON.stringify(clipFixtures, null, 2) + '\n');
  } finally {
    state.memoryRefused = false;
    DEVICE.host.sessions = originalSessions;
    await page.evaluate(() => { document.documentElement.style.zoom = '1'; });
    await page.emulateMedia({ forcedColors: 'none', reducedMotion: 'no-preference' });
  }

  // **A RELEASE WITH NO INSTALLER SAYS SO, AND DRAWS NO DOOR.** The installer's home is Access now,
  // so the fresh boot after the stub stops holding the file is read there: the disclosure states
  // the sentence, and no download link exists anywhere on the page.
  state.installerAvailable = false;
  await page.evaluate(() => localStorage.removeItem('summrise.selected.device'));
  await page.goto(base + '/', { waitUntil: 'domcontentloaded' });
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  await clickWorkspace('Access');
  await page.getByRole('heading', { name: 'Access', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  await page.locator('details.access-setup > summary').click();
  await page.getByText(INSTALLER_SENTENCE).waitFor({ timeout: waitBudget(10_000) });
  if ((await page.getByRole('link', { name: 'Download Windows installer' }).count()) !== 0) {
    throw new Error('the unavailable installer still drew a download link');
  }
  step('with no installer staged Access states the sentence and draws no link');
  // Back to the console returns to the destination that was open, so restore Home for the
  // sign-in panel leg below (it waits on Home's h1 after Back).
  await clickWorkspace('Overview');
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });

  // **THE SIGN-IN PANEL HAS AN ADDRESS.** A cold boot at `#signin` draws the panel even with the
  // gate's session in force — no sign-out gesture first — and Back returns to the console still
  // signed in (audit-39 F6). The signed-in panel is headed by its state, not by a second invitation
  // to sign in (audit-40 F8).
  await page.goto(base + '/#signin', { waitUntil: 'domcontentloaded' });
  await page.getByRole('heading', { name: 'You are signed in' }).waitFor({ timeout: waitBudget(10_000) });
  if (new URL(page.url()).hash !== '#signin') {
    throw new Error(`#signin was rewritten to ${new URL(page.url()).hash}`);
  }
  await page.getByText('This tab is already signed in.').waitFor({ timeout: waitBudget(10_000) });
  await page.getByRole('button', { name: 'Back to the console' }).click();
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  await page.waitForFunction(() => window.location.hash === '#home', null, { timeout: waitBudget(10_000) });
  step('the sign-in panel answers at #signin, and Back returns to the console still signed in');

  // **C6 RECOVERY-GAP CONTRACT (fixture-driven, one code path).** Every sentence, instant, key and
  // case order below comes from the fixture read above; none is duplicated here. The derived
  // `/fleet` answer is injected in memory, the clock is pinned at local noon (above), and every new
  // leg awaits DOM state with `locator.waitFor` only — no live-clock waits, no screenshot-only checks.
  // Earlier legs may have cleared the remembered machine; seed it so the deep link has a device.
  // The failure-planting leg below clears this key itself, so nothing leaks past this block.
  await page.evaluate((id) => localStorage.setItem('summrise.selected.device', id), DEVICE.id);
  const c6Case = (name) => {
    const value = c6.cases[name];
    if (!value) throw new Error(`c6 fixture has no case "${name}"`);
    return value;
  };
  const c6Line = page.locator('.system-page .recovery-line');
  const c6Ready = page.locator('.system-page .started-line');
  const c6GotoMachine = async () => {
    // A hash-only goto is a same-document navigation and would keep the pre-mutation fleet answer.
    // A reload is the real wire read: it re-fetches /fleet with the injected in-memory values.
    await page.evaluate(() => { if (location.hash !== '#device/machine') location.hash = '#device/machine'; });
    await page.reload({ waitUntil: 'domcontentloaded' });
    await c6Ready.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
  };
  const c6SetOutage = (outage) => {
    if (outage === null || outage === undefined) delete DEVICE.last_outage;
    else DEVICE.last_outage = { ...outage };
  };
  const c6FleetRow = async () => {
    const rows = await page.evaluate(() => fetch('/fleet').then((response) => response.json()));
    const row = rows.find((entry) => entry.id === DEVICE.id);
    if (!row) throw new Error('c6: /fleet has no measured device');
    return row;
  };
  const c6AssertLine = async (name, c, width, expectedSource) => {
    await c6Line.waitFor({ state: 'visible', timeout: waitBudget(10_000) });
    const text = (await c6Line.innerText()).trim();
    if (text !== c.web_text) throw new Error(`c6 ${name} @${width}: text "${text}" != "${c.web_text}"`);
    const title = (await c6Line.getAttribute('title')) ?? '';
    if (!title.includes(c6.return_instant.iso)) {
      throw new Error(`c6 ${name} @${width}: title "${title}" misses ${c6.return_instant.iso}`);
    }
    const source = await c6Line.getAttribute('data-recovery-source');
    if (source !== expectedSource) {
      throw new Error(`c6 ${name} @${width}: data-recovery-source "${source}" != "${expectedSource}"`);
    }
    return { text, title, source };
  };

  // 1. DEVICE GAP: the device-reported 41 m gap renders the same copy, an exact ISO title and the
  //    semantic `device` attribution at both widths. The wire value is recorded but never served.
  {
    const original = DEVICE.last_outage;
    const c = c6Case('valid_41m');
    const wireFrame = { [c6.wire.key]: c.channel_gap_ms };
    try {
      c6SetOutage(c.last_outage);
      for (const width of c6.widths) {
        await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
        await c6GotoMachine();
        const got = await c6AssertLine('device_gap_41m_source_device', c, width, c.web_attribute);
        step(`c6_device_gap_41m_source_device @${width}: "${got.text}", ISO title, source="${got.source}" (wire ${c6.wire.key}=${wireFrame[c6.wire.key]})`);
      }
    } finally {
      c6SetOutage(original);
    }
  }

  // 2. BOTH SOURCES: a console pair beats the device gap; /fleet carries exactly the three keys and
  //    no raw channel_gap_ms of its own.
  {
    const original = DEVICE.last_outage;
    const c = c6Case('both_sources');
    try {
      c6SetOutage(c.last_outage);
      await page.setViewportSize({ width: 1280, height: 900 });
      await c6GotoMachine();
      const got = await c6AssertLine('both_sources_console_wins', c, 1280, c.web_attribute);
      const row = await c6FleetRow();
      const keys = Object.keys(row.last_outage ?? {}).sort();
      const expectedKeys = [...c6.wire.last_outage_keys].sort();
      if (JSON.stringify(keys) !== JSON.stringify(expectedKeys)) {
        throw new Error(`c6 both sources: /fleet keys ${JSON.stringify(keys)} != ${JSON.stringify(expectedKeys)}`);
      }
      if (c6.wire.key in row) throw new Error(`c6 both sources: raw ${c6.wire.key} leaked into /fleet`);
      step(`c6_both_sources_console_wins: "${got.text}", source="${got.source}", /fleet keys ${keys.join(',')} only`);
    } finally {
      c6SetOutage(original);
    }
  }

  // 3. RESTART INSIDE THE GAP: the exact restart sentence wins, no duration leaks, ISO title kept.
  //    `uptime_s` is derived so the console start sits in the middle of the 41 m window.
  {
    const original = DEVICE.last_outage;
    const originalUptime = state.c6HealthUptimeS;
    const c = c6Case('restart_inside_gap');
    const base = c.last_outage;
    const beganAt = base.back_at_ms - base.away_ms;
    // The browser clock is pinned to the gate's NOW, so derive uptime from that same instant: the
    // page computes consoleStartedAt = NOW - uptime_s*1000, which lands mid-gap with zero skew.
    state.c6HealthUptimeS = Math.max(0, (NOW - (beganAt + base.away_ms / 2)) / 1000);
    try {
      c6SetOutage(base);
      await c6GotoMachine();
      // /health lands after the first fleet render; wait for the sentence, not merely for a line.
      await page.locator('.system-page .recovery-line', { hasText: c.web_text })
        .waitFor({ state: 'visible', timeout: waitBudget(10_000) });
      const text = (await c6Line.innerText()).trim();
      if (text !== c.web_text) throw new Error(`c6 restart: text "${text}" != "${c.web_text}"`);
      if (text.includes('back after')) throw new Error('c6 restart: a duration leaked into the restart sentence');
      const title = (await c6Line.getAttribute('title')) ?? '';
      if (!title.includes(c6.return_instant.iso)) throw new Error(`c6 restart: title "${title}" misses ${c6.return_instant.iso}`);
      if ((await c6Line.getAttribute('data-recovery-source')) !== c.web_attribute) {
        throw new Error(`c6 restart: data-recovery-source is not "${c.web_attribute}"`);
      }
      step('c6_restart_sentence_no_duration: exact sentence, no duration, ISO title kept');
    } finally {
      c6SetOutage(original);
      state.c6HealthUptimeS = originalUptime;
    }
  }

  // 4. INVALID GAPS: under-floor still serves the 3-key outage but draws no line; every rejected
  //    wire value omits `last_outage` entirely and draws no line.
  {
    const original = DEVICE.last_outage;
    try {
      for (const name of c6.invalid_case_order) {
        const c = c6Case(name);
        c6SetOutage(c.last_outage);
        await c6GotoMachine();
        const count = await c6Line.count();
        if (count !== 0) throw new Error(`c6 ${name}: drew ${count} recovery line(s)`);
        const row = await c6FleetRow();
        if (c.expect_last_outage_absent) {
          if ('last_outage' in row) throw new Error(`c6 ${name}: /fleet still serves last_outage`);
        } else {
          const keys = Object.keys(row.last_outage ?? {}).sort();
          const expectedKeys = [...c6.wire.last_outage_keys].sort();
          if (JSON.stringify(keys) !== JSON.stringify(expectedKeys)) {
            throw new Error(`c6 ${name}: /fleet keys ${JSON.stringify(keys)} != ${JSON.stringify(expectedKeys)}`);
          }
        }
        step(`c6_invalid_gaps_no_line: ${name} draws no line, serves ${c.expect_last_outage_absent ? 'no' : 'a 3-key'} outage`);
      }
    } finally {
      c6SetOutage(original);
    }
  }

  // 5. UPPER BOUNDARY + FORMATTING: 30 d is accepted; the span boundaries format exactly.
  {
    const original = DEVICE.last_outage;
    try {
      for (const name of ['exactly_30d', ...c6.format_case_order]) {
        const c = c6Case(name);
        c6SetOutage(c.last_outage);
        await c6GotoMachine();
        const got = await c6AssertLine(name, c, 1280, c.web_attribute);
        step(`c6_format_${name}: "${got.text}" from fixture`);
      }
    } finally {
      c6SetOutage(original);
    }
  }

  // 6. ORDINARY FRAME: no raw wire key in /fleet or the rendered DOM; restore and re-render for
  //    the legs that follow.
  {
    const original = DEVICE.last_outage;
    try {
      c6SetOutage(null);
      await c6GotoMachine();
      if (await c6Line.count() !== 0) throw new Error('c6 ordinary frame: drew a recovery line');
      const row = await c6FleetRow();
      if (c6.wire.key in row) throw new Error(`c6 ordinary frame: raw ${c6.wire.key} in /fleet`);
      const body = await page.locator('.system-page').innerText();
      if (body.includes(c6.wire.key)) throw new Error(`c6 ordinary frame: raw ${c6.wire.key} in DOM`);
      step('c6_ordinary_frame_no_key: no raw wire key in /fleet or DOM');
    } finally {
      c6SetOutage(original);
      await c6GotoMachine();
    }
  }

  // **ONE FAILED READ IS STATED ONCE, ON ITS PAGE (audit-44 F3).** A fresh boot answers `/fleet`
  // with 500: Home owns the one statement and the one Retry, and the shell banner does not repeat
  // it. The banner used to be a fixed layer at the window's top; it now lives in the shell's row
  // between the header and the page, which the refused enrollment below measures.
  state.failFleet = true;
  await page.evaluate(() => localStorage.removeItem('summrise.selected.device'));
  await page.goto(base + '/', { waitUntil: 'domcontentloaded' });
  await page.getByRole('heading', { name: 'Overview', exact: true, level: 1 }).waitFor({ timeout: waitBudget(10_000) });
  const statement = page.getByText('The console could not read the machine list.', {
    exact: true
  });
  await statement.waitFor({ timeout: waitBudget(10_000) });
  if ((await page.getByRole('alert').count()) !== 0) {
    throw new Error('a failed fleet read also drew the shell banner');
  }
  if ((await statement.count()) !== 1) {
    throw new Error('the failed fleet read did not state its failure exactly once');
  }
  if ((await page.getByRole('button', { name: 'Retry' }).count()) !== 1) {
    throw new Error('the failed fleet read did not own exactly one Retry');
  }
  const failureTopbar = await page.locator('.topbar').boundingBox();
  const failureNotice = await page.locator('.notice').first().boundingBox();
  if (
    !failureTopbar ||
    !failureNotice ||
    failureNotice.y < failureTopbar.y + failureTopbar.height
  ) {
    throw new Error('the failed read notice is not below the topbar');
  }
  step('a failed fleet read states one sentence on its page, with one Retry and no shell banner');

  // The banner's own placement: a refused enrollment (an action no page below owns) draws it in
  // the `alerts` row. The topbar is 52 px at this width; the banner's box must start below it, and
  // stay in the content work plane with a reachable Dismiss control.
  state.failEnroll = true;
  await page
    .getByRole('main')
    .getByRole('button', { name: 'Add a machine' })
    .click();
  const banner = page.locator('.alert-banner').first();
  await banner.waitFor({ timeout: waitBudget(10_000) });
  await banner.getByText('The console could not create an enrollment code.').waitFor({
    timeout: waitBudget(10_000)
  });
  const topbar = await page.locator('.topbar').boundingBox();
  const stack = await page.locator('.alert-stack').boundingBox();
  const bannerBox = await banner.boundingBox();
  if (!topbar || !stack || !bannerBox) {
    throw new Error('the topbar or the failure banner has no box');
  }
  const headerBottom = topbar.y + topbar.height;
  if (stack.y < headerBottom || bannerBox.y < headerBottom) {
    throw new Error(
      `the banner's row starts at y ${stack.y} and the banner at y ${bannerBox.y}, ` +
        `over a topbar that ends at ${headerBottom}`
    );
  }
  const bannerMain = await page.locator('main#main').boundingBox();
  if (!bannerMain || bannerBox.x < bannerMain.x - 1 || bannerBox.x + bannerBox.width > bannerMain.x + bannerMain.width + 1) throw new Error('The failure banner escapes the A3 content work plane');
  if ((await page.getByRole('alert').count()) !== 1) {
    throw new Error('the action failure drew more than one banner');
  }
  if ((await banner.getByRole('button', { name: 'Dismiss' }).count()) !== 1) {
    throw new Error('the action failure banner lost its Dismiss control');
  }
  step(
    `the action failure banner sits below the topbar (row y ${Math.round(stack.y)}, ` +
      `banner y ${Math.round(bannerBox.y)} > ${Math.round(headerBottom)}), bounded by its work plane`
  );

  // **A PUSH UPDATES THE PAGE, AND NOTHING POLLS IN THE MEANTIME (C13/C14).** The five-second
  // sampler this page used to run read `/fleet`, `/audit`, `/audit/day`, `/audit/source` and
  // `/tokens`; this leg measures the same paths over a window longer than that period. The audit
  // family has no fallback left at all - it is stream-owned - so its counts must not move; the fleet
  // and the token names keep one documented minute-long fallback, so at most one read of each is
  // allowed in eleven seconds. Then one activity frame is pushed: the page must draw it, reread no
  // window, and refresh the day exactly once (its debounced companion read).
  await clickWorkspace('Activity');
  await page.getByRole('heading', { name: 'Activity', exact: true }).waitFor({ timeout: waitBudget(10_000) });
  // The fleet scope is the page's, and a previous leg may have narrowed it to one machine. Measure
  // the unwidened page, and let the scope's own read settle before counting anything.
  const allMachinesForRealtime = page.getByRole('button', { name: 'All machines', exact: true });
  if ((await allMachinesForRealtime.count()) > 0) {
    await allMachinesForRealtime.first().click();
    await page.waitForTimeout(waitBudget(1_500));
  }
  const watched = ['/fleet', '/audit', '/audit/day', '/audit/source', '/tokens'];
  const before = Object.fromEntries(watched.map((path) => [path, countOf(path)]));
  // A reload would replace the document (and silently make every count below meaningless), so the
  // document's own time origin is read before and after the wait. `navigation` timing entries are
  // not used: this browser context reports none.
  // R4 residual, deliberately NOT scaled: this is an 11 s observation window proving the stream-owned
  // page does not poll, not a wait for readiness. Scaling it would only lengthen the proof; the step
  // sentence below still states 11 s, and the assertion is unchanged at every WAIT_SCALE.
  const timeOrigin = await page.evaluate(() => performance.timeOrigin);
  await page.waitForTimeout(11_000);
  const after = Object.fromEntries(watched.map((path) => [path, countOf(path)]));
  const grew = watched.filter((path) =>
    path.startsWith('/audit') ? after[path] !== before[path] : after[path] - before[path] > 1
  );
  if (grew.length > 0) {
    throw new Error(
      'periodic requests are back: ' +
        grew.map((path) => `${path} ${before[path]}→${after[path]}`).join(', ')
    );
  }
  const timeOriginAfter = await page.evaluate(() => performance.timeOrigin);
  if (timeOriginAfter !== timeOrigin) throw new Error('the page reloaded itself during the wait');
  const auditBefore = countOf('/audit');
  const dayBefore = countOf('/audit/day');
  const sourceBefore = countOf('/audit/source');
  const marker = `realtime-push-${Date.now()}`;
  pushEvent('activity', {
    ...AUDIT_LINE,
    ts_ms: NOW,
    sentence: marker,
    tool: 'files.read',
    caller: 'client'
  });
  await page.getByText(marker).first().waitFor({ timeout: waitBudget(10_000) });
  // The day is the one companion read a pushed line owes; it is debounced, not immediate.
  await page.waitForTimeout(waitBudget(1_500));
  if (countOf('/audit') !== auditBefore) {
    throw new Error(`a pushed line reread the window (${auditBefore}→${countOf('/audit')})`);
  }
  if (countOf('/audit/day') !== dayBefore + 1) {
    throw new Error(
      `the pushed line refreshed the day ${countOf('/audit/day') - dayBefore} times, not once`
    );
  }
  if (countOf('/audit/source') !== sourceBefore + 1) {
    throw new Error(
      `the pushed line refreshed the source ${countOf('/audit/source') - sourceBefore} times, not once`
    );
  }
  step(
    `a pushed activity line drew "${marker}" with no window reread and exactly one day read; ` +
      `${watched.join(', ')} stayed still (the fleet family at most once) for 11 s`
  );

  // **A FAILURE PLANTED BY THIS SCRIPT IS NOT A CONSOLE ERROR.** The installer leg above answers
  // `/installer` with a 500 on purpose, and the browser reports every 500 as a console error; the
  // audit's job is to catch failures the PRODUCT causes, so the deliberate one is removed by the
  // sentence that describes it. Nothing else is filtered: a real 500 still fails the run.
  if (state.fleetToolsRequests !== 0) {
    throw new Error(
      `the page asked the retired /fleet/:id/tools live read ${state.fleetToolsRequests}x (D1/O21)`
    );
  }
  if (unhandledRequests.length) throw new Error('Unhandled fixture requests: ' + unhandledRequests.join(' ;; '));
  const planted = errors.filter((line) => /status of 500 \(Internal Server Error\)/.test(String(line)));
  if (planted.length > 0) {
    console.log(
      `browser-gate: ${planted.length} planted 500(s) excused — the installer leg breaks that read on purpose`
    );
  }
  const expectedSurfaces = ['signin', 'home', 'machines', 'activity', 'access', 'terminal', 'screen', 'files', 'runs', 'tools', 'machine'];
  const coveredSurfaces = new Set(rendered.map((entry) => entry.surface));
  if (expectedSurfaces.some((surface) => !coveredSurfaces.has(surface))) throw new Error(`Missing A3 active surfaces: ${expectedSurfaces.filter((surface) => !coveredSurfaces.has(surface)).join(', ')}`);
  const realErrors = errors.filter((line) => !planted.includes(line));
  if (realErrors.length > 0) throw new Error('console errors: ' + realErrors.join(' ;; '));
  if (touchFailures.length) {
    throw new Error(`${touchFailures.length} touch target failure(s): ${touchFailures.join(' || ')}`);
  }
  console.log(
    `browser-gate: PASS — ${steps.length} steps, ${state.writes.length} bytes written, marker echoed, ` +
      `too-old cursor refused ${state.oldCursorRefusals}x, paged ${state.limitedReads} limited read(s) ` +
      `from ${state.limitedFrom}, stream resumed at ${state.retainedFrom}`
  );
  console.log(`browser-gate: screenshots in ${OUT}`);
  process.exitCode = 0;
} catch (error) {
  failureSummary = {
    source: 'gate',
    message: error?.message ?? String(error),
    stack: error?.stack ?? null,
    at: new Date().toISOString()
  };
  console.error('browser-gate: FAIL —', error.message);
  try {
    await page.screenshot({ path: path.join(OUT, 'failure.png') });
  } catch {
    /* the page is already gone */
  }
  process.exitCode = 1;
} finally {
  try {
    if (ax) { try { await ax.flushSummary(); } catch {} try { await ax.close(); } catch {} }
    // R8: close the inputs once and log the end beside the start header.
    finalizeInputs();
    const passed = process.exitCode === 0;
    console.log(
      `browser-gate: end ${inputs.endedAt} — loadavg ${formatLoad(inputs.endLoadavg)}, ` +
        `${Math.round(freemem() / 1048576)} MiB free, ${passed ? 'PASS' : 'FAIL'} (exit ${passed ? 0 : 1}), ` +
        `WAIT_SCALE ${WAIT_SCALE}`
    );
    const artifact = {
      inputs,
      passed,
      checks: rendered,
      ...(failureSummary ? { failure: failureSummary } : {})
    };
    await writeFile(path.join(OUT, 'rendered.json'), JSON.stringify(artifact, null, 2) + '\n');
    await writeFile(path.join(OUT, 'inputs.json'), JSON.stringify(inputs, null, 2) + '\n');
    artifactsWritten = true;
  } finally {
    try { await context.close(); } finally {
      server.closeAllConnections();
      await new Promise((resolve) => server.close(resolve));
    }
  }
}
