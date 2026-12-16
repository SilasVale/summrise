#!/usr/bin/env node
// device-gate.mjs — the C5c-6 device-origin browser gate: the real hub-device page, the real
// local-entry page, and nothing in between.
//
// `gate:browser` drives the page against an in-process fixture `/mcp` and proves the page's
// behaviour; this gate boots the real `summrise-device` binary and proves the path the operator
// actually uses. It has two legs:
//
//   hub    (default) — a throwaway hub-role data directory (`scripts/hub-entry-fixture.sh init`
//          with the public test root pin, `--designate-hub`), the hub serving the embedded page
//          from its entry origin, `--login-link` → the one-time code → `/` → `/next` → two
//          HttpOnly/Secure cookies, the page's first-visit identity pin, then the real page's
//          Device → Terminal → New session: a real pty on the hub self target through `/mcp`.
//          The page is assertion-capable (`/health.features.assertion=1`): it mints at
//          `/principal/assertion` before the first `/mcp`, and every `/mcp` call carries the
//          principal credential (no credential-less 401; the observed order is `/health` →
//          `/principal/assertion` → first `/mcp` with credential). The gate types
//          `gate-device-marker-<hex>` (no Enter) and waits for xterm to echo it, then joins the
//          pty phase's reads: for the operator session, exactly one `terminal.create` `entry_route`
//          ingress (`mcp.proxy`, target = the hub, 200), exactly one target allow begin/end pair on
//          the shared trace, the pty's session transaction bracket (one `txn.begin` allow pair
//          whose end names the started transaction, and the `txn` id on every write/resize begin),
//          and the same one-to-one for every `terminal.write` the typed line produced. The page
//          leaves its `terminal.stream` read open while attached: that one `terminal.read` begin
//          has a `terminal.stream` ingress (200) and no end yet at audit-read time, recorded as
//          `openStreamReads`; every other observed call has exactly one end.
//
//          Then it drives a real Required non-terminal page action: the Files tab uploads a marker
//          text file through `files.write` (the page's B2b work umbrella, `src/terminalTxn.ts`).
//          The Files tab's first `files.list` lazily creates a hidden pty (`terminal.create` with
//          the page's fixed hidden-session goal) and begins one persistent work transaction on it
//          (`txn.begin`, purpose `the operator's page work on this machine`); the upload's
//          `files.write` and the listing refresh ride that transaction as the top-level `txn`
//          argument. The gate joins those calls the same way (one `mcp.proxy` ingress → one allow
//          begin → one end, shared trace, captured `/mcp` args carry the same txn id), proves the
//          uploaded bytes on the device's files root, removes the file, and proves the hidden
//          session the device lists is absent from the page's tabs, session card and Sessions
//          dialog. It also self-checks the page's umbrella constants and Required tool table
//          against `src/terminalTxn.ts` before driving it, so a rename in the page fails by name.
//
//          It also asserts the console is gone from the path: no console process, no console arguments or
//          channel request, no `sessions.json` anywhere, one hash-only `entry-sessions.json` row
//          with no raw cookie, the login code spent and absent, no `console.json`/`console-token.json`
//          (and no `entry-sessions.json.bak`) under the hub data dir, no console field in
//          `role.json`, the retired entry installer probe (`/installer`) answering closed 404 (C5e),
//          and the page's `<meta name="console-version">` equal to `/health.version`.
//
//   local  — a plain `summrise-device` (no hub role, no mesh, no console link, no install token)
//          serving its loopback local entry. The same embedded page renders in local scope
//          (`/session` says `scope:"local"`, `via:"local"`), the rail and the phone bar carry no
//          Access destination at 1280 and 390, a direct `#access` draws the hub-only copy, no
//          hub/control/forward read is asked (zero `/fleet`, `/tokens`, `/grants`, `/workspace`,
//          `/enroll`, `/members`, `/audit/join`, `/audit` window, `/journal/day`, `/mcp*`,
//          `/devices*`), every closed hub route answers 404 `not_found`, `/mcp`
//          without the install token is 401, `/entry/identity` is 404, `/journal/read` and
//          `/events` show this device only, and the data directory holds no control, token,
//          session or audit store. The local page's pre-existing closed probes (`/api/panel/
//          bootstrap`, `/entry/identity`, `/installer`, `/audit/day`, `/audit/source`) are allowed
//          only as 404 `not_found`, never as data; they are recorded as a page-hygiene follow-up.
//
// The gate refuses to weaken a product check to pass: if the real page disables New session, if a
// terminal call is refused, or if the local page asks a hub-only route, the gate fails with the
// observation and the evidence rather than substituting a different path.
//
// Linux-local: the pty leg needs a real shell and a real Chromium; Windows real-machine acceptance
// stays M6, and the two-device mesh call is `journal_fanout` / M6.
//
// Usage:
//   node scripts/device-gate.mjs [--local-only | --hub-only]
//
// Environment:
//   SUMMRISE_CONSOLE_GRANT_KEY            REQUIRED. The fixture's public test root pin
//                                         48075a59…15dd (never a production key). The helper script
//                                         always writes that root; another value is refused.
//   GATE_DEVICE_BIN                       the `summrise-device` binary to test (default
//                                         $CARGO_TARGET_DIR/debug/summrise-device, else
//                                         device/target/debug/summrise-device). Missing or built
//                                         without the pin → rebuilt automatically with the pin.
//   GATE_DEVICE_NO_BUILD=1                never build; fail (exit 2) when the binary is missing or
//                                         carries a stale pin.
//   PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH   the Chromium to launch (else Playwright's discovery).
//   CONSOLE_GATE_ROOT                     artifact root; default a fresh tmp dir. Created if absent
//                                         (gate-certify passes a fresh per-attempt directory).
//   GATE_DEVICE_KEEP=1                    keep the throwaway fixture data/install directories.
//   GATE_DEVICE_WAIT_SCALE                integer >= 1 multiplying every wait budget (default 1).
//
// Exit codes: 0 both requested legs passed; 1 a leg failed (failure.json + screenshot + tails);
// 2 usage, environment or binary/browser configuration error.
//
// Artifacts (in CONSOLE_GATE_ROOT or the tmp dir): evidence.json always; on failure failure.json
// (list), failure-<leg>.json and failure-<leg>.png; the clean run's screenshots
// hub-device.png / local-home.png / local-access.png / local-390.png and the served artifacts'
// logs. Evidence carries `legs.hub.workTxn` (the hidden work session, its work transaction, the
// call order and the UI-filter proof) and `legs.hub.nonTerminal` (the real `files.write` upload
// and the `files.list` calls that ride the same txn), plus `legs.hub.workAudit` (the full-log
// one-to-one re-read). No cookie value, login code, token or file content is ever written to an
// artifact (the upload marker and the path on disk are the only file facts).

import { chromium } from 'playwright';
import { createHash, randomBytes } from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import {
  closeSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync
} from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';
import { findChromium } from './journey-harness.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const REPO = path.resolve(WEB, '..', '..', '..');
const DIST_INDEX = path.join(WEB, 'dist', 'index.html');
const FIXTURE_ROOT_PIN = '48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd';
const RELEASE_VERSION = '2.1.0-gate';
const PIN_EXPORT = `export SUMMRISE_CONSOLE_GRANT_KEY=${FIXTURE_ROOT_PIN}`;
const ENTRY_SESSIONS_SCHEMA = 'entry.sessions.v1';
const ENTRY_IDENTITY_SCHEMA = 'entry.identity.v1';
const PIN_KEY_PREFIX = 'summrise.entryIdentity.pin:';
const ASSERTION_COOKIES = ['summrise_entry', 'summrise_entry_refresh'];
const HEX32 = /^[0-9a-f]{32}$/;
const HEX64 = /^[0-9a-f]{64}$/;
const SCRIPT = 'device-gate';

// The page's B2b work umbrella (src/terminalTxn.ts). The gate pins the page's own constants and
// Required no-session tool table here and self-checks them against the source before driving the
// page, so a rename or a table change in the page fails the gate by name instead of silently
// weakening the join. PAGE_TXN_PURPOSE / PAGE_TXN_SESSION_GOAL are the page's exported literals;
// PAGE_REQUIRED_NO_SESSION_TOOLS is the page's exported table (verified there against the device
// registry's TxnPolicy::Required set).
const PAGE_TXN_PURPOSE = "the operator's page work on this machine";
const PAGE_TXN_SESSION_GOAL = "the operator page's hidden work-transaction session — do not attach";
const PAGE_REQUIRED_NO_SESSION_TOOLS = [
  'browser.close',
  'browser.eval',
  'browser.navigate',
  'browser.open',
  'browser.screenshot',
  'browser.shutdown',
  'files.list',
  'files.mkdir',
  'files.read',
  'files.write',
  'host.restart',
  'memory.list',
  'memory.search',
  'monitor.add',
  'monitor.probe',
  'monitor.remove',
  'plugins.add',
  'plugins.logs',
  'plugins.remove',
  'plugins.restart',
  'runs.exec',
  'screen.capture',
  'system.net_test',
  'system.process_kill'
];

// ---------- CLI, environment, artifact root ------------------------------------------------

function usageText() {
  return `Usage: node scripts/device-gate.mjs [--local-only | --hub-only]

The device-origin browser gate (C5c-6): real hub-entry login-code + page + pty marker + a Files
upload over the page's work transaction, and the local-entry scope/absence leg. Environment:
SUMMRISE_CONSOLE_GRANT_KEY (required; fixture pin
${FIXTURE_ROOT_PIN}), GATE_DEVICE_BIN, GATE_DEVICE_NO_BUILD, PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
CONSOLE_GATE_ROOT, GATE_DEVICE_KEEP, GATE_DEVICE_WAIT_SCALE. Exit 0 pass, 1 fail, 2 usage/config.`;
}

function usageFail(message) {
  console.error(`${SCRIPT}: ${message}`);
  console.error(`${SCRIPT}: usage: node scripts/device-gate.mjs [--local-only | --hub-only]`);
  process.exit(2);
}

function parseArgs(argv) {
  const options = { hub: true, local: true, help: false };
  for (const arg of argv) {
    if (arg === '--local-only') options.hub = false;
    else if (arg === '--hub-only') options.local = false;
    else if (arg === '--help' || arg === '-h') options.help = true;
    else usageFail(`unknown argument ${JSON.stringify(arg)}`);
  }
  if (!options.hub && !options.local) usageFail('--local-only and --hub-only cannot both be given');
  return options;
}

const OPTIONS = parseArgs(process.argv.slice(2));
if (OPTIONS.help) {
  console.log(usageText());
  process.exit(0);
}

const PIN = (process.env.SUMMRISE_CONSOLE_GRANT_KEY ?? '').trim();
if (PIN === '') {
  usageFail(
    `SUMMRISE_CONSOLE_GRANT_KEY is required: the hub fixture root is pinned at build time.\n` +
      `  run: ${PIN_EXPORT}\n` +
      `(the fixture helper always writes this public test root; it is never a production key)`
  );
}
if (PIN !== FIXTURE_ROOT_PIN) {
  usageFail(
    `SUMMRISE_CONSOLE_GRANT_KEY does not match the hub fixture root pin ${FIXTURE_ROOT_PIN}.\n` +
      `The fixture helper always writes that public test root, and a binary built with another ` +
      `pin would refuse the fixture.\n  run: ${PIN_EXPORT}`
  );
}

const WAIT_SCALE = (() => {
  const raw = process.env.GATE_DEVICE_WAIT_SCALE;
  if (raw === undefined || raw === '') return 1;
  if (!/^[1-9][0-9]*$/.test(raw)) {
    usageFail(`GATE_DEVICE_WAIT_SCALE must be an integer >= 1 (got ${JSON.stringify(raw)})`);
  }
  return Number(raw);
})();
const wait = (ms) => Math.round(ms * WAIT_SCALE);

const OUT = process.env.CONSOLE_GATE_ROOT
  ? path.resolve(process.env.CONSOLE_GATE_ROOT)
  : mkdtempSync(path.join(os.tmpdir(), 'summrise-gate-device-'));
mkdirSync(OUT, { recursive: true });
const KEEP = process.env.GATE_DEVICE_KEEP === '1';
/** Set by main() before either leg runs: the verified binary under test. */
let BIN = null;

const CHROMIUM = (() => {
  const found = findChromium();
  if (!found || !existsSync(found)) {
    usageFail(
      `no Chromium found (${found || 'none'}); set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH or install ` +
        `the Playwright Chromium (cd tools/playwright && npm ci && npx playwright install --with-deps chromium)`
    );
  }
  return found;
})();

// ---------- small utilities ----------------------------------------------------------------

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const sha256Hex = (text) => createHash('sha256').update(text).digest('hex');
const tail = (text, limit = 2000) => (text.length <= limit ? text : text.slice(-limit));

/** Remove every secret-shaped token from text that may reach a log or an artifact. */
function redact(text) {
  return String(text ?? '')
    .replace(/([?&]code=)[0-9a-f]{64}/gi, '$1<redacted>')
    .replace(/(summrise_entry(?:_refresh)?=)[^;\s"']+/gi, '$1<redacted>')
    .replace(/(srm_)[0-9a-f]{64}/g, '$1<redacted>');
}

function jsonWrite(file, value) {
  writeFileSync(file, JSON.stringify(value, null, 2) + '\n');
}

function readJsonl(file) {
  if (!existsSync(file)) return [];
  const rows = [];
  for (const line of readFileSync(file, 'utf8').split('\n')) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    try {
      rows.push(JSON.parse(trimmed));
    } catch {
      /* a torn line is not a row */
    }
  }
  return rows;
}

/** The target's audit log, with one rotation generation when present. */
function readEvents(dataDir) {
  return [...readJsonl(path.join(dataDir, 'events.1.jsonl')), ...readJsonl(path.join(dataDir, 'events.jsonl'))];
}

/** Relative paths of every file under root (POSIX separators), sorted. */
function walkFiles(root) {
  const out = [];
  const visit = (dir) => {
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const full = path.join(dir, entry.name);
      const rel = path.relative(root, full).split(path.sep).join('/');
      if (entry.isDirectory()) visit(full);
      else out.push(rel);
    }
  };
  visit(root);
  return out.sort();
}

function modeOctal(file) {
  return (statSync(file).mode & 0o777).toString(8).padStart(3, '0');
}

async function poll(fn, { timeoutMs, intervalMs = 150, label = 'condition', abort = null }) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  for (;;) {
    if (abort) {
      const stopped = abort();
      if (stopped) throw new Error(`${label}: ${stopped}`);
    }
    try {
      const value = await fn();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    if (Date.now() >= deadline) {
      throw new Error(
        `${label}: timed out after ${timeoutMs} ms${lastError ? ` (${lastError.message})` : ''}`
      );
    }
    await sleep(Math.min(intervalMs, Math.max(10, deadline - Date.now())));
  }
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function assertEqual(actual, expected, what) {
  if (actual !== expected) {
    throw new Error(`${what} is ${JSON.stringify(actual)}, expected ${JSON.stringify(expected)}`);
  }
}

function hostFacts() {
  return {
    node: process.version,
    platform: process.platform,
    arch: process.arch,
    cpus: os.cpus().length,
    loadavg: os.loadavg(),
    freememMiB: Math.round(os.freemem() / 1048576),
    totalmemMiB: Math.round(os.totalmem() / 1048576)
  };
}

/** The served page the Rust stamp produces: only the console-version meta's content changes. */
function stampExpected(distHtml, version) {
  return distHtml.replace(/<meta\b[^>]*>/g, (tag) => {
    const name = /\bname\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(tag);
    const nameValue = name ? name[1] ?? name[2] ?? name[3] : null;
    if (nameValue !== 'console-version') return tag;
    return tag.replace(
      /(\bcontent\s*=\s*)(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i,
      (match, prefix, dq, sq, bare) => {
        const value = dq ?? sq ?? bare;
        return value === '__CONSOLE_VERSION__' ? `${prefix}"${version}"` : match;
      }
    );
  });
}

function pageMetaVersion(html) {
  for (const tag of html.match(/<meta\b[^>]*>/g) || []) {
    const name = /\bname\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(tag);
    const nameValue = name ? name[1] ?? name[2] ?? name[3] : null;
    if (nameValue !== 'console-version') continue;
    const content = /\bcontent\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i.exec(tag);
    return content ? content[1] ?? content[2] ?? content[3] : null;
  }
  return null;
}

// ---------- processes, ports, HTTP, child processes -----------------------------------------

async function freePorts(count) {
  const servers = [];
  const ports = [];
  try {
    for (let index = 0; index < count; index += 1) {
      const server = net.createServer();
      await new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(0, '127.0.0.1', resolve);
      });
      servers.push(server);
      ports.push(server.address().port);
    }
  } finally {
    await Promise.all(
      servers.map((server) => new Promise((resolve) => server.close(resolve)))
    );
  }
  if (new Set(ports).size !== count) throw new Error(`allocated duplicate loopback ports: ${ports}`);
  return ports;
}

function runOneShot(bin, args, { timeout = 60_000, env = {} } = {}) {
  const result = spawnSync(bin, args, {
    cwd: REPO,
    env: { ...process.env, ...env },
    encoding: 'utf8',
    timeout
  });
  return {
    status: result.status,
    stdout: result.stdout ?? '',
    stderr: result.stderr ?? '',
    error: result.error ? result.error.message : null
  };
}

/** One process table snapshot from /proc (Linux) or ps. */
function processTable() {
  const rows = [];
  if (existsSync('/proc')) {
    for (const entry of readdirSync('/proc')) {
      if (!/^\d+$/.test(entry)) continue;
      try {
        const raw = readFileSync(`/proc/${entry}/cmdline`, 'utf8');
        const argv = raw.split('\0').filter(Boolean);
        if (argv.length === 0) continue;
        rows.push({ pid: Number(entry), argv, cmdline: argv.join(' ') });
      } catch {
        /* the process went away while we read it */
      }
    }
    return rows;
  }
  const ps = spawnSync('ps', ['-eo', 'pid=,args='], { encoding: 'utf8' });
  for (const line of (ps.stdout ?? '').split('\n')) {
    const match = /^\s*(\d+)\s+(.*)$/.exec(line);
    if (!match) continue;
    rows.push({ pid: Number(match[1]), argv: match[2].split(/\s+/), cmdline: match[2] });
  }
  return rows;
}

/** No console executable may be running, and no process may carry a console-link flag. */
function scanConsole() {
  const table = processTable();
  const consoleProcesses = table
    .filter((row) => /(^|\/)summrise-console(\.exe)?$/i.test(row.argv[0] || ''))
    .map((row) => ({ pid: row.pid, cmdline: redact(row.cmdline).slice(0, 240) }));
  const flagProcesses = table
    .filter((row) =>
      row.argv.some(
        (arg) =>
          arg === '--console-url' ||
          arg.startsWith('--console-url=') ||
          arg === '--console-token-file' ||
          arg.startsWith('--console-token-file=')
      )
    )
    .map((row) => ({ pid: row.pid, cmdline: redact(row.cmdline).slice(0, 240) }));
  const mentions = table
    .filter(
      (row) =>
        !consoleProcesses.some((match) => match.pid === row.pid) && /summrise-console/.test(row.cmdline)
    )
    .map((row) => ({ pid: row.pid, cmdline: redact(row.cmdline).slice(0, 160) }));
  return { consoleProcesses, flagProcesses, mentions, processCount: table.length };
}

async function httpGet(url, { timeoutMs = 20_000, headers = {}, redirect = 'follow' } = {}) {
  const response = await fetch(url, {
    redirect,
    headers,
    signal: AbortSignal.timeout(timeoutMs)
  });
  const text = await response.text();
  return {
    status: response.status,
    headers: Object.fromEntries(response.headers.entries()),
    text,
    json() {
      return JSON.parse(text);
    }
  };
}

async function inPageJson(page, route) {
  return page.evaluate(async (p) => {
    const response = await fetch(p, { headers: { accept: 'application/json' } });
    const text = await response.text();
    let body;
    try {
      body = JSON.parse(text);
    } catch {
      body = text;
    }
    return { status: response.status, body };
  }, route);
}

async function waitForHealth(base, { timeoutMs, child, label }) {
  const url = `${base}/health`;
  let last = null;
  return poll(
    async () => {
      try {
        const response = await httpGet(url, { timeoutMs: 3000 });
        if (response.status === 200) {
          last = response.json();
          return last;
        }
        last = { status: response.status, body: tail(response.text, 200) };
      } catch (error) {
        last = { error: error.message };
      }
      return null;
    },
    {
      timeoutMs,
      label,
      abort: () =>
        child && child.exitCode !== null
          ? `the device exited with code ${child.exitCode} before ${label} answered`
          : null
    }
  ).catch((error) => {
    throw new Error(`${error.message} (last: ${JSON.stringify(last)})`);
  });
}

function startChild(bin, args, logPath, extraEnv = {}) {
  const fd = openSync(logPath, 'a');
  const child = spawn(bin, args, {
    cwd: REPO,
    env: { ...process.env, ...extraEnv },
    stdio: ['ignore', fd, fd]
  });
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
    /* already gone */
  }
  await Promise.race([new Promise((resolve) => child.once('exit', resolve)), sleep(graceMs)]);
  if (child.exitCode === null && child.signalCode === null) {
    try {
      child.kill('SIGKILL');
    } catch {
      /* already gone */
    }
    await Promise.race([new Promise((resolve) => child.once('exit', resolve)), sleep(1000)]);
  }
}

// ---------- binary discovery / build --------------------------------------------------------

function resolveBinary() {
  const explicit = process.env.GATE_DEVICE_BIN;
  const cargoTarget = process.env.CARGO_TARGET_DIR
    ? path.resolve(REPO, process.env.CARGO_TARGET_DIR)
    : null;
  if (explicit) {
    const bin = path.resolve(REPO, explicit);
    const targetDir = cargoTarget ?? (bin.endsWith('/debug/summrise-device') ? path.dirname(path.dirname(bin)) : null);
    return { bin, targetDir, source: 'GATE_DEVICE_BIN' };
  }
  const targetDir = cargoTarget ?? path.join(REPO, 'device', 'target');
  return { bin: path.join(targetDir, 'debug', 'summrise-device'), targetDir, source: 'default target dir' };
}

function binaryHasPin(bin) {
  try {
    return readFileSync(bin).includes(Buffer.from(PIN));
  } catch {
    return false;
  }
}

/** The binary under test; builds it with the pin when missing or stale (unless NO_BUILD). */
function ensureBinary() {
  const resolved = resolveBinary();
  const stale = () => !existsSync(resolved.bin) || !binaryHasPin(resolved.bin);
  let built = false;
  if (stale()) {
    if (process.env.GATE_DEVICE_NO_BUILD === '1') {
      usageFail(
        `GATE_DEVICE_BIN=${JSON.stringify(resolved.bin)} is ${existsSync(resolved.bin) ? 'not built with the fixture pin' : 'missing'} ` +
          `and GATE_DEVICE_NO_BUILD=1; build it first: cargo build --manifest-path device/Cargo.toml -p summrise-device (with ${PIN_EXPORT})`
      );
    }
    const buildLog = path.join(OUT, 'device-build.log');
    const env = { ...process.env, SUMMRISE_CONSOLE_GRANT_KEY: PIN };
    if (resolved.targetDir) env.CARGO_TARGET_DIR = resolved.targetDir;
    console.log(
      `${SCRIPT}: building summrise-device with the fixture pin into ${resolved.targetDir ?? 'the default target dir'} (log ${buildLog})`
    );
    const build = spawnSync(
      'cargo',
      ['build', '--manifest-path', path.join(REPO, 'device', 'Cargo.toml'), '-p', 'summrise-device'],
      { cwd: REPO, env, encoding: 'utf8', timeout: 30 * 60_000 }
    );
    writeFileSync(buildLog, `${build.stdout ?? ''}${build.stderr ?? ''}`);
    built = true;
    if (build.status !== 0) {
      usageFail(
        `the pinned summrise-device build failed (exit ${build.status ?? 'spawn error'}): ${redact(tail(build.stderr ?? '', 800))}`
      );
    }
    if (stale()) {
      usageFail(
        `after building, ${resolved.bin} still does not exist or does not carry the fixture pin ${PIN}. ` +
          `Set GATE_DEVICE_BIN to the binary you built with ${PIN_EXPORT}.`
      );
    }
  }
  const bytes = readFileSync(resolved.bin);
  return {
    bin: resolved.bin,
    source: resolved.source,
    built,
    sha256: createHash('sha256').update(bytes).digest('hex'),
    pinVerified: binaryHasPin(resolved.bin)
  };
}

// ---------- Playwright plumbing -------------------------------------------------------------

/** One listener bundle shared by both legs. */
/**
 * Parse a `/mcp` tools/call response body (JSON-RPC `result.content[].text` JSON, or a bare
 * structured payload) into the page's answer object. Returns null when it is not that shape.
 */
function parseToolAnswer(text) {
  let message;
  try {
    message = JSON.parse(text);
  } catch {
    return null;
  }
  const result = message?.result ?? message;
  const parts = Array.isArray(result?.content) ? result.content : [];
  for (const part of parts) {
    if (part?.type === 'text' && typeof part.text === 'string') {
      try {
        return JSON.parse(part.text);
      } catch {
        /* a text part that is not JSON is not this page's answer */
      }
    }
  }
  if (result?.structuredContent !== undefined) return result.structuredContent;
  return result && typeof result === 'object' ? result : null;
}

/** Compact answer summary for the calls the work-txn join needs (never file content). */
function summarizeToolAnswer(tool, answer) {
  if (tool === 'terminal.create') {
    return { id: typeof answer?.id === 'string' ? answer.id : null, kind: typeof answer?.kind === 'string' ? answer.kind : null };
  }
  if (tool === 'txn.begin') {
    return {
      txn: typeof answer?.txn === 'string' ? answer.txn : null,
      session: typeof answer?.session === 'string' ? answer.session : null,
      outcome: typeof answer?.outcome === 'string' ? answer.outcome : null
    };
  }
  if (tool === 'terminal.list') {
    const rows = Array.isArray(answer) ? answer : Array.isArray(answer?.items) ? answer.items : [];
    return {
      rows: rows.length,
      ids: rows.map((row) => (typeof row?.id === 'string' ? row.id : null)).filter(Boolean),
      goals: rows
        .map((row) => (typeof row?.goal === 'string' ? row.goal : typeof row?.goal?.text === 'string' ? row.goal.text : null))
        .filter(Boolean)
    };
  }
  return null;
}

/**
 * Gate self-check: the page source still exports the umbrella constants and Required no-session
 * table this gate asserts. It parses the built page's own source (the repo's source of truth for
 * what the bundle was built from) so drift fails loudly in the gate, not in a mysterious refusal.
 */
function checkPageUmbrellaSource() {
  const sourceFile = path.join(WEB, 'src', 'terminalTxn.ts');
  assert(existsSync(sourceFile), `page umbrella source is missing: ${sourceFile}`);
  const source = readFileSync(sourceFile, 'utf8');
  const literal = (name) => {
    const match = new RegExp(`export const ${name} =\\s*"([^"]+)";`).exec(source);
    return match ? match[1] : null;
  };
  const purpose = literal('PAGE_TXN_PURPOSE');
  const goal = literal('PAGE_TXN_SESSION_GOAL');
  const listMatch = /export const PAGE_REQUIRED_NO_SESSION_TOOLS = \[([\s\S]*?)\] as const;/.exec(source);
  const tools = listMatch ? [...listMatch[1].matchAll(/"([^"]+)"/g)].map((match) => match[1]) : [];
  assertEqual(purpose, PAGE_TXN_PURPOSE, 'page umbrella purpose (src/terminalTxn.ts vs gate)');
  assertEqual(goal, PAGE_TXN_SESSION_GOAL, 'page umbrella hidden-session goal (src/terminalTxn.ts vs gate)');
  assertEqual(tools.length, PAGE_REQUIRED_NO_SESSION_TOOLS.length, 'page umbrella Required tool count (src/terminalTxn.ts vs gate)');
  assertEqual(
    [...tools].sort().join(','),
    [...PAGE_REQUIRED_NO_SESSION_TOOLS].sort().join(','),
    'page umbrella Required tool set (src/terminalTxn.ts vs gate)'
  );
  return { source: 'src/terminalTxn.ts', purpose, goal, requiredTools: tools.length };
}

function attachPageListeners(page, origin, state) {
  const requests = [];
  const badResponses = [];
  const badBodies = [];
  const responseBodies = [];
  const setCookies = [];
  const pageErrors = [];
  const consoleErrors = [];
  const entryIdentityResponses = [];
  const mcpCalls = [];

  page.on('request', (request) => {
    let url;
    try {
      url = new URL(request.url());
    } catch {
      return;
    }
    if (url.origin !== origin) return;
    const entry = {
      method: request.method(),
      path: url.pathname,
      search: url.search,
      at: Date.now()
    };
    requests.push(entry);
    if (request.method() === 'POST' && url.pathname === '/mcp') {
      let tool = null;
      let callArgs = {};
      try {
        const parsed = JSON.parse(request.postData() ?? '{}');
        tool = parsed?.request?.params?.name ?? null;
        callArgs = parsed?.request?.params?.arguments ?? {};
      } catch {
        /* a malformed body is a finding of its own */
      }
      // Only the framing fields the audit join needs — never a file body (files.write carries
      // base64 content), a target, or anything token-shaped. `txn`/`goal`/`session`/`purpose` are
      // the page's own request arguments, as sent.
      const arg = (key) => (typeof callArgs?.[key] === 'string' ? callArgs[key] : null);
      const requestHeaders = request.headers();
      mcpCalls.push({
        request,
        tool,
        at: entry.at,
        credential: Boolean(requestHeaders['x-summrise-principal-credential']),
        args: {
          txn: arg('txn'),
          session: arg('session'),
          goal: arg('goal'),
          kind: arg('kind'),
          path: arg('path'),
          encoding: arg('encoding'),
          purpose: arg('purpose')
        }
      });
    }
  });
  page.on('response', (response) => {
    let url;
    try {
      url = new URL(response.url());
    } catch {
      return;
    }
    if (url.origin !== origin) return;
    const record = {
      status: response.status(),
      method: response.request().method(),
      path: url.pathname,
      search: url.search,
      at: Date.now()
    };
    if (record.status >= 400) {
      badResponses.push(record);
      response
        .text()
        .then((text) => {
          badBodies.push({ ...record, body: tail(text, 200) });
        })
        .catch(() => {});
    }
    if (url.pathname === '/entry/identity') {
      entryIdentityResponses.push({ at: new Date().toISOString(), status: record.status });
    }
    if (url.pathname === '/next' || url.pathname === '/session' || url.pathname === '/auth') {
      // Playwright's sync `headersArray()` is empty for a redirect response here; `allHeaders()`
      // carries the raw `set-cookie` (multiple cookies joined by a newline on one field).
      response
        .allHeaders()
        .then((headers) => {
          const raw = headers['set-cookie'];
          if (!raw) return;
          for (const value of raw.split('\n')) {
            const [pair] = value.split(';');
            const name = pair.split('=')[0];
            const attributes = value.slice(pair.length + 1).replace(/\s+/g, ' ').trim();
            setCookies.push({ path: url.pathname, status: record.status, name, attributes });
          }
        })
        .catch(() => {
          /* headers unavailable */
        });
    }
    if (url.pathname === '/mcp') {
      const at = record.at;
      // Playwright hands back the same Request object the request handler saw: match by identity,
      // never by timing, so concurrent calls (resize/read/write) cannot swap their answers.
      const call = mcpCalls.find((entry) => entry.request === response.request()) ?? null;
      response
        .text()
        .then((text) => {
          if (call) {
            call.response = { status: record.status, bytes: Buffer.byteLength(text), at };
            const answer = summarizeToolAnswer(call.tool, parseToolAnswer(text));
            // The calls the work-txn join reads keep a compact answer: the created id / started
            // txn / listed session ids+goals. A tool outside that set keeps none (no bodies); a
            // failed parse keeps a short raw peek so the evidence shows the response's shape.
            const meaningful =
              answer !== null &&
              Object.values(answer).some(
                (value) => value !== null && value !== 0 && !(Array.isArray(value) && value.length === 0)
              );
            if (meaningful) call.answer = answer;
            else if (['terminal.create', 'txn.begin', 'terminal.list', 'files.write', 'files.list'].includes(call.tool)) {
              call.answer = { rawPeek: tail(text, 160) };
            }
          }
          responseBodies.push({ status: record.status, bytes: Buffer.byteLength(text), at, tool: call?.tool ?? null });
        })
        .catch(() => {});
    }
  });
  page.on('pageerror', (error) => {
    pageErrors.push(redact(error?.message ?? String(error)).slice(0, 400));
  });
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(redact(message.text()).slice(0, 400));
  });

  state.listeners = { requests, badResponses, badBodies, responseBodies, setCookies, pageErrors, consoleErrors, entryIdentityResponses, mcpCalls };
  return state.listeners;
}

/** Console errors are only allowed when they are the browser's report of an expected HTTP refusal. */
function assertPageErrors(listeners, expectedBad) {
  const allowed = expectedBad.map((entry) => ({ path: entry.path, status: entry.status }));
  const unexpected = listeners.badResponses.filter(
    (entry) => !allowed.some((ok) => ok.path === entry.path && ok.status === entry.status)
  );
  assert(
    unexpected.length === 0,
    `unexpected HTTP failure(s) from the page: ${unexpected
      .map((entry) => `${entry.status} ${entry.method} ${entry.path}${entry.search}`)
      .join('; ')}`
  );
  assert(
    listeners.pageErrors.length === 0,
    `uncaught page error(s): ${listeners.pageErrors.join(' || ')}`
  );
  const resourceErrors = listeners.consoleErrors.filter((line) =>
    /Failed to load resource: the server responded with a status of (\d+)/.test(line)
  );
  const otherErrors = listeners.consoleErrors.filter((line) => !resourceErrors.includes(line));
  assert(
    otherErrors.length === 0,
    `console error(s) other than expected resource refusals: ${otherErrors.join(' || ')}`
  );
  assert(
    resourceErrors.length <= listeners.badResponses.length + 1,
    `console reported ${resourceErrors.length} failed resources for ${listeners.badResponses.length} recorded HTTP refusal(s)`
  );
}

function expectedBadFor(leg) {
  return leg === 'hub'
    ? [
        { path: '/api/panel/bootstrap', status: 404 }, // local-bootstrap probe on a hub origin
        // C5e retired the two entry installer rows (`installer.facts`, `installer.download`): the
        // page's old closed probe now answers closed 404 like any unknown entry route. The gate
        // only sees `/installer` (the page does not request `/installer/download`; the entry route
        // tests pin both closed).
        { path: '/installer', status: 404 }
      ]
    : [
        { path: '/api/panel/bootstrap', status: 404 }, // F2: the local entry mounts no panel bootstrap
        { path: '/entry/identity', status: 404 }, // local entry has no entry identity document
        { path: '/installer', status: 404 }, // installer facts are hub-only
        { path: '/audit/day', status: 404 }, // known page gap: rereadDay on local scope
        { path: '/audit/source', status: 404 } // known page gap: the same reread's companion
      ];
}

/**
 * C5e / S5 P4 hub-side console-link absence findings.
 *
 * A hub data directory carries no node deployment link (`console.json`), no boot credential
 * (`console-token.json`), no `.bak` sibling of `entry-sessions.json`, and its `role.json` names
 * no console field. Returns the findings so the caller asserts every list is empty: the proof is
 * a failing assertion, not merely the `dataFiles` evidence. (The local leg keeps its own
 * `forbiddenNames`/allowed-whitelist for the local-entry node; node B's "credential present,
 * link absent" split stays in `journal_fanout.rs` F3 and the smokes.)
 */
function hubConsoleLinkFindings(allFiles, roleDoc) {
  const bannedFiles = ['console.json', 'console-token.json'];
  const presentConsoleFiles = allFiles.filter((file) => bannedFiles.includes(path.basename(file)));
  const entrySessionBaks = allFiles.filter((file) => path.basename(file) === 'entry-sessions.json.bak');
  const roleConsoleFields = ['console', 'console_url', 'console_token_file'].filter(
    (field) => roleDoc !== null && typeof roleDoc === 'object' && field in roleDoc
  );
  return {
    bannedFiles,
    presentConsoleFiles,
    entrySessionBaks,
    roleConsoleFields,
    roleTextNamesConsole: roleDoc === null || typeof roleDoc !== 'object' || /console/i.test(JSON.stringify(roleDoc))
  };
}

async function screenshotPath(page, file) {
  try {
    await page.screenshot({ path: file, fullPage: false });
    return file;
  } catch {
    return null;
  }
}

async function pageDiagnosis(page) {
  if (!page) return { url: null, text: null, alerts: [] };
  let text = null;
  let alerts = [];
  try {
    text = redact(await page.evaluate(() => document.body.innerText)).slice(0, 2500);
  } catch {
    /* page gone */
  }
  try {
    alerts = (await page.locator('.alert-stack, [role="alert"], [data-slot="error"]').allInnerTexts())
      .map((line) => redact(line).trim())
      .filter(Boolean);
  } catch {
    /* none */
  }
  return { url: page.url().replace(/code=[0-9a-f]{64}/gi, 'code=<redacted>'), text, alerts };
}

/** The recent terminal rows of the target's audit log, as a short diagnosis. */
function terminalAuditTail(dataDir) {
  try {
    const rows = readEvents(dataDir).filter(
      (row) => typeof row.tool === 'string' && row.tool.startsWith('terminal.')
    );
    return rows.slice(-24).map((row) => ({
      event: row.event,
      tool: row.tool,
      decision: row.decision,
      ok: row.ok,
      error_kind: row.error_kind,
      call: row.call,
      args: row.args
    }));
  } catch {
    return [];
  }
}

function terminalFailureHint(rows) {
  const denied = rows.filter((row) => row.event === 'begin' && row.decision !== 'allow');
  if (denied.length === 0) return '';
  const kinds = [...new Set(rows.filter((row) => row.event === 'end' && row.error_kind).map((row) => row.error_kind))];
  const tools = [...new Set(denied.map((row) => row.tool))];
  return `; the target refused ${tools.join('/')} (${kinds.join(', ') || 'no error kind'}) — a page-side transaction/session refusal, not a transport failure`;
}

// ---------- shared page assertions ----------------------------------------------------------

async function waitForApp(page, { timeoutMs, side }) {
  await page.waitForFunction(
    () => {
      const text = document.body.innerText || '';
      return text.includes('Skip to content') && /(Overview|Access is on the hub)/.test(text);
    },
    null,
    { timeout: timeoutMs }
  );
  // The notice (when the origin has an identity route) is decided before the app draws; by the
  // time the shell text is in the DOM, its presence or absence is a fact.
  const gotIt = page.getByRole('button', { name: 'Got it' });
  let noticeShown = false;
  if ((await gotIt.count()) > 0) {
    noticeShown = true;
    await gotIt.first().click();
  }
  await page
    .getByRole('heading', { name: 'Overview', exact: true, level: 1 })
    .waitFor({ timeout: timeoutMs })
    .catch(() => {});
  return { noticeShown, side };
}

function assertStampedPage(served, label) {
  assert(served.status === 200, `${label}: expected HTTP 200, got ${served.status}`);
  assert(/id="root"/.test(served.text), `${label}: the served page has no <div id="root"> skeleton`);
  const meta = pageMetaVersion(served.text);
  assert(meta === RELEASE_VERSION, `${label}: <meta name="console-version"> is ${JSON.stringify(meta)}, expected ${JSON.stringify(RELEASE_VERSION)}`);
  const dist = readFileSync(DIST_INDEX, 'utf8');
  const expected = stampExpected(dist, RELEASE_VERSION);
  if (served.text !== expected) {
    throw new Error(
      `${label}: the served page is not the committed dist/index.html with the version stamp applied ` +
        `(served ${served.text.length} bytes, expected ${expected.length} bytes)`
    );
  }
  return {
    metaVersion: meta,
    rootPresent: true,
    distSha256: sha256Hex(dist),
    servedSha256: sha256Hex(served.text),
    stampedExact: true,
    bytes: served.text.length
  };
}

// ---------- hub leg -------------------------------------------------------------------------

async function runHubLeg() {
  const state = { leg: 'hub', phase: 'setup', dirs: null, pid: null, marker: null };
  const root = path.join(OUT, 'run-hub');
  const dirs = {
    root,
    data: path.join(root, 'data'),
    install: path.join(root, 'install'),
    logs: path.join(root, 'logs')
  };
  state.dirs = dirs;
  mkdirSync(dirs.logs, { recursive: true });
  let child = null;
  let browser = null;
  let page = null;
  const evidence = {
    leg: 'hub',
    releaseVersion: RELEASE_VERSION,
    fixtureRoot: KEEP ? root : null,
    phases: []
  };

  try {
    // --- fixture + hub boot ----------------------------------------------------------------
    state.phase = 'fixture:init';
    const [entryPort, devicePort] = await freePorts(2);
    const init = runOneShot('bash', [
      path.join(REPO, 'scripts', 'hub-entry-fixture.sh'),
      'init',
      '--data', dirs.data,
      '--install', dirs.install,
      '--entry-bind', `127.0.0.1:${entryPort}`,
      '--allowed-host', 'localhost',
      '--allowed-host', '127.0.0.1'
    ]);
    assert(
      init.status === 0,
      `hub-entry-fixture.sh init failed (exit ${init.status}): ${redact(tail(init.stderr, 600))}`
    );
    const fixtureOut = Object.fromEntries(
      init.stdout
        .split('\n')
        .map((line) => line.trim())
        .filter((line) => line.includes('='))
        .map((line) => {
          const index = line.indexOf('=');
          return [line.slice(0, index), line.slice(index + 1)];
        })
    );
    assertEqual(fixtureOut.root_public_key, PIN, 'fixture root_public_key');
    assert(HEX64.test(fixtureOut.hub_node_id ?? ''), `fixture hub_node_id is not 64 hex: ${fixtureOut.hub_node_id}`);
    assertEqual(fixtureOut.entry_bind, `127.0.0.1:${entryPort}`, 'fixture entry_bind');
    const hubId = fixtureOut.hub_node_id;

    const roleText = readFileSync(path.join(dirs.data, 'role.json'), 'utf8');
    const role = JSON.parse(roleText);
    assertEqual(role.role, 'hub', 'role.json role');
    assertEqual(role.entry.bind, `127.0.0.1:${entryPort}`, 'role.json entry.bind');
    assert(!/console/i.test(roleText), 'role.json names a console endpoint; the hub fixture must be console-free');
    evidence.fixture = {
      entryPort,
      devicePort,
      hubId,
      role: { role: role.role, entry: role.entry, control: role.control }
    };

    state.phase = 'fixture:designate';
    const designate = runOneShot(BIN, ['--designate-hub', '--data', dirs.data]);
    assert(
      designate.status === 0,
      `summrise-device --designate-hub failed (exit ${designate.status}): ${redact(tail(designate.stderr, 600))}`
    );
    const designated =
      /^hub designated: workspace=([0-9a-f]{32}) epoch=1 hub=([0-9a-f]{64}) binding=written devices=1 tokens=0$/.exec(
        designate.stdout.trim()
      );
    assert(designated, `unexpected --designate-hub output: ${redact(tail(designate.stdout, 300))}`);
    assertEqual(designated[2], hubId, 'designated hub id');
    const workspace = designated[1];
    evidence.workspace = workspace;

    state.phase = 'hub:start';
    const hubArgs = [
      '--install', dirs.install,
      '--data', dirs.data,
      '--port', String(devicePort),
      '--release-version', RELEASE_VERSION
    ];
    assert(
      !hubArgs.some((arg) => arg.startsWith('--console')),
      `the hub child args name a console link: ${hubArgs.join(' ')}`
    );
    evidence.hubArgs = hubArgs;
    evidence.console = { urlFlagInArgs: false, tokenFileFlagInArgs: false };
    child = startChild(BIN, hubArgs, path.join(dirs.logs, 'hub.log'));
    state.pid = child.pid;
    const entryBase = `http://localhost:${entryPort}`;
    const deviceBase = `http://127.0.0.1:${devicePort}`;

    state.phase = 'hub:health';
    const health = await waitForHealth(entryBase, {
      timeoutMs: wait(20_000),
      child,
      label: 'hub entry /health'
    });
    assertEqual(health.status, 'ok', 'hub /health status');
    assertEqual(health.version, RELEASE_VERSION, 'hub /health version');
    assertEqual(health.entry, true, 'hub /health entry');
    assertEqual(health.role, 'hub', 'hub /health role');
    assertEqual(health.scope, 'hub', 'hub /health scope');
    assertEqual(health.devices, 1, 'hub /health devices');
    assertEqual(health.online, 1, 'hub /health online (self presence counts the hub)');
    assertEqual(health.features?.assertion, 1, 'hub /health features.assertion');
    evidence.health = health;

    // --- login link + cookies + sessions store -----------------------------------------------
    state.phase = 'signin:login-link';
    const loginLink = runOneShot(BIN, ['--login-link', entryBase, '--data', dirs.data]);
    assert(
      loginLink.status === 0,
      `summrise-device --login-link failed (exit ${loginLink.status}): ${redact(tail(loginLink.stderr, 500))}`
    );
    const linkMatch = /^(http:\/\/localhost:(\d+)\/?\?code=([0-9a-f]{64}))\s*$/m.exec(loginLink.stdout.trim());
    assert(linkMatch, `unexpected --login-link output: ${redact(tail(loginLink.stdout, 200))}`);
    assertEqual(Number(linkMatch[2]), entryPort, '--login-link port');
    const loginUrl = linkMatch[1];
    const loginCode = linkMatch[3];
    const codePath = path.join(dirs.data, 'control', 'login.code');
    assert(
      loginLink.stderr.includes(`wrote ${codePath} (valid two minutes)`),
      `--login-link stderr did not name the written login.code: ${redact(tail(loginLink.stderr, 300))}`
    );
    assert(existsSync(codePath), 'login.code was not written under <data>/control');
    assertEqual(modeOctal(codePath), '600', 'login.code mode');
    const codeDoc = JSON.parse(readFileSync(codePath, 'utf8'));
    assertEqual(
      Object.keys(codeDoc).sort().join(','),
      'code_hash,expires_at_ms,workspace',
      'login.code field set'
    );
    assert(HEX64.test(codeDoc.code_hash), 'login.code code_hash is not 64 hex');
    assertEqual(codeDoc.code_hash, sha256Hex(loginCode), 'login.code code_hash is not SHA-256 of the minted code');
    assertEqual(codeDoc.workspace, workspace, 'login.code workspace');
    assert(typeof codeDoc.expires_at_ms === 'number' && codeDoc.expires_at_ms > Date.now(), 'login.code expiry is not in the future');
    assert(!readFileSync(codePath, 'utf8').includes(loginCode), 'login.code holds the plaintext code');
    assert(!existsSync(path.join(dirs.data, 'login.code')), '<data>/login.code exists at the data root');
    evidence.loginCode = {
      linkShape: `http://localhost:${entryPort}/?code=<64 hex>`,
      file: 'control/login.code',
      mode: '600',
      fields: Object.keys(codeDoc).sort(),
      hashOnly: true,
      plaintextAbsent: true,
      atRootAbsent: true
    };

    state.phase = 'signin:browser';
    browser = await chromium.launch({
      executablePath: CHROMIUM,
      headless: true,
      args: ['--no-sandbox']
    });
    const context = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      locale: 'en-US'
    });
    page = await context.newPage();
    page.setDefaultTimeout(wait(30_000));
    page.setDefaultNavigationTimeout(wait(30_000));
    const listeners = attachPageListeners(page, entryBase, state);

    state.phase = 'signin:navigate';
    await page.goto(loginUrl, { waitUntil: 'domcontentloaded', timeout: wait(30_000) });
    const cookies = await poll(
      async () => {
        const all = await context.cookies();
        const mine = all.filter((cookie) => ASSERTION_COOKIES.includes(cookie.name));
        return mine.length === ASSERTION_COOKIES.length ? mine : null;
      },
      { timeoutMs: wait(15_000), label: 'entry cookies after /next' }
    );
    const landing = new URL(page.url());
    assertEqual(landing.origin, entryBase, 'landing origin');
    assertEqual(landing.pathname, '/', 'landing path');
    const cookieSummary = [];
    for (const name of ASSERTION_COOKIES) {
      const cookie = cookies.find((entry) => entry.name === name);
      assert(cookie, `cookie ${name} was not stored by the browser`);
      assertEqual(cookie.domain, 'localhost', `cookie ${name} domain (host-only)`);
      assertEqual(cookie.path, '/', `cookie ${name} path`);
      assertEqual(cookie.httpOnly, true, `cookie ${name} HttpOnly`);
      assertEqual(cookie.secure, true, `cookie ${name} Secure`);
      assertEqual(cookie.sameSite, 'Lax', `cookie ${name} SameSite`);
      assert(cookie.expires > Date.now() / 1000, `cookie ${name} has no future expiry`);
      cookieSummary.push({
        name,
        domain: cookie.domain,
        path: cookie.path,
        httpOnly: cookie.httpOnly,
        secure: cookie.secure,
        sameSite: cookie.sameSite,
        maxAgeRemainingS: Math.round(cookie.expires - Date.now() / 1000),
        valueLength: cookie.value.length
      });
    }
    const rawSetCookies = await poll(
      async () => {
        const found = listeners.setCookies.filter((entry) => entry.path === '/next' && entry.name);
        return ASSERTION_COOKIES.every((name) => found.some((entry) => entry.name === name)) ? found : null;
      },
      { timeoutMs: wait(5000), label: 'raw Set-Cookie headers on /next' }
    );
    for (const name of ASSERTION_COOKIES) {
      const raw = rawSetCookies.find((entry) => entry.name === name);
      assert(raw, `no raw Set-Cookie for ${name} on /next`);
      assert(
        /^Path=\/; HttpOnly; Secure; SameSite=Lax; Max-Age=[1-9][0-9]*$/.test(raw.attributes),
        `cookie ${name} attributes are ${JSON.stringify(raw.attributes)}`
      );
      assert(!/Domain=/i.test(raw.attributes), `cookie ${name} carries a Domain attribute`);
    }
    evidence.cookies = cookieSummary;
    evidence.rawSetCookieAttributes = rawSetCookies.map((entry) => ({ name: entry.name, attributes: entry.attributes }));
    evidence.landing = { origin: entryBase, pathname: landing.pathname, hash: landing.hash };

    state.phase = 'signin:spend';
    await poll(() => !existsSync(codePath), { timeoutMs: wait(8000), label: 'login.code spent after sign-in' });
    assert(!existsSync(path.join(dirs.data, 'login.code')), '<data>/login.code exists after sign-in');
    evidence.loginCode.spentAfterSignIn = true;

    const sessionsFiles = walkFiles(dirs.data).filter((file) => path.basename(file) === 'entry-sessions.json');
    assertEqual(sessionsFiles.length, 1, 'entry-sessions.json file count');
    assertEqual(sessionsFiles[0], 'entry-sessions.json', 'entry-sessions.json location');
    const sessionsPath = path.join(dirs.data, 'entry-sessions.json');
    const sessionsText = readFileSync(sessionsPath, 'utf8');
    const sessionsDoc = JSON.parse(sessionsText);
    assertEqual(sessionsDoc.schema, ENTRY_SESSIONS_SCHEMA, 'entry-sessions schema');
    assert(Array.isArray(sessionsDoc.rows) && sessionsDoc.rows.length === 1, `entry-sessions rows is ${sessionsDoc.rows?.length}, expected 1`);
    const row = sessionsDoc.rows[0];
    assertEqual(
      Object.keys(row).sort().join(','),
      'created_at_ms,csrf,epoch,expires_at_ms,id,principal_id,refresh_hash,role,workspace',
      'entry-sessions row field set'
    );
    assert(/^[0-9a-f]{16}$/.test(row.id), 'entry-sessions row id is not 16 hex');
    assert(HEX64.test(row.refresh_hash), 'entry-sessions refresh_hash is not 64 hex');
    assert(HEX64.test(row.csrf), 'entry-sessions csrf is not 64 hex');
    assert(HEX32.test(row.principal_id), 'entry-sessions principal_id is not 32 hex');
    assertEqual(row.workspace, workspace, 'entry-sessions row workspace');
    assertEqual(row.role, 'admin', 'entry-sessions row role');
    assertEqual(row.epoch, 1, 'entry-sessions row epoch');
    for (const cookie of cookies) {
      assert(!sessionsText.includes(cookie.value), `entry-sessions.json contains the raw ${cookie.name} value`);
      assert(row.refresh_hash !== cookie.value, 'entry-sessions refresh_hash is the raw refresh cookie');
    }
    assert(!sessionsText.includes(loginCode), 'entry-sessions.json contains the spent login code');
    assert(!readdirSync(dirs.data).includes('sessions.json'), 'sessions.json exists under the hub data dir');
    evidence.entrySessions = {
      files: 1,
      schema: sessionsDoc.schema,
      rows: 1,
      rowFields: Object.keys(row).sort(),
      hashOnly: true,
      rawCookieAbsent: true,
      mode: modeOctal(sessionsPath)
    };

    // --- page boot, identity, meta/version ---------------------------------------------------
    state.phase = 'page:boot';
    const firstVisit = await waitForApp(page, { timeoutMs: wait(30_000), side: 'hub' });
    assert(firstVisit.noticeShown, 'the fresh browser showed no first-visit identity notice');
    evidence.firstVisit = firstVisit;
    const pin = await poll(
      () =>
        page.evaluate((prefix) => {
          const key = Object.keys(localStorage).find((entry) => entry.startsWith(prefix));
          return key ? { key, value: localStorage.getItem(key) } : null;
        }, PIN_KEY_PREFIX),
      { timeoutMs: wait(10_000), label: 'entry identity pin in localStorage' }
    );
    let pinDoc = null;
    try {
      pinDoc = JSON.parse(pin.value);
    } catch {
      /* reported below */
    }
    assert(pinDoc && pinDoc.device_id === hubId, `identity pin does not name the hub device: ${redact(pin.value)}`);
    assertEqual(pin.key, `${PIN_KEY_PREFIX}${entryBase}`, 'identity pin key (origin-scoped)');
    evidence.identityPin = { key: pin.key, deviceId: pinDoc.device_id };

    state.phase = 'page:identity';
    assert(
      listeners.entryIdentityResponses.length > 0 &&
        listeners.entryIdentityResponses.every((entry) => entry.status === 200),
      `the page's /entry/identity read(s) were not all 200: ${JSON.stringify(listeners.entryIdentityResponses)}`
    );
    const nonce = randomBytes(16).toString('hex');
    const identity = await inPageJson(page, `/entry/identity?nonce=${nonce}`);
    assertEqual(identity.status, 200, '/entry/identity status');
    assertEqual(identity.body.schema, ENTRY_IDENTITY_SCHEMA, '/entry/identity schema');
    assertEqual(identity.body.device_id, hubId, '/entry/identity device_id');
    assertEqual(identity.body.host, 'localhost', '/entry/identity host');
    assertEqual(identity.body.nonce, nonce, '/entry/identity nonce echo');
    assertEqual(identity.body.tls?.mode, 'proxy', '/entry/identity tls.mode');
    assertEqual(identity.body.tls?.spki_sha256, null, '/entry/identity tls.spki_sha256');
    assert(/^[0-9a-f]{128}$/.test(identity.body.signature ?? ''), '/entry/identity signature is not 128 hex');
    evidence.entryIdentity = {
      schema: identity.body.schema,
      deviceId: identity.body.device_id,
      host: identity.body.host,
      nonceEchoed: true,
      tls: identity.body.tls,
      bootStatuses: listeners.entryIdentityResponses.map((entry) => entry.status)
    };

    state.phase = 'page:session';
    const session = await inPageJson(page, '/session');
    assertEqual(session.status, 200, '/session status');
    assertEqual(session.body.authenticated, true, '/session authenticated');
    assertEqual(session.body.via, 'entry', '/session via');
    assertEqual(session.body.scope, 'hub', '/session scope');
    assertEqual(session.body.role, 'admin', '/session role');
    assertEqual(session.body.workspace, workspace, '/session workspace');
    assert(HEX32.test(session.body.principal_id ?? ''), '/session principal_id is not 32 hex');
    assert(typeof session.body.expires_at_ms === 'number' && session.body.expires_at_ms > Date.now(), '/session expiry is not in the future');
    evidence.session = {
      authenticated: true,
      via: session.body.via,
      scope: session.body.scope,
      role: session.body.role,
      workspace: session.body.workspace,
      principalId: session.body.principal_id,
      expiresAtMs: session.body.expires_at_ms
    };

    state.phase = 'page:meta';
    const rootPage = await httpGet(`${entryBase}/`);
    evidence.page = assertStampedPage(rootPage, 'hub GET /');
    assertEqual(evidence.page.metaVersion, health.version, 'page meta console-version vs /health.version');
    const appPage = await httpGet(`${entryBase}/app`);
    assertEqual(appPage.status, 200, 'hub GET /app status');
    assertEqual(appPage.text, rootPage.text, 'hub /app body vs / body');
    assertEqual(evidence.page.metaVersion, RELEASE_VERSION, 'page meta console-version vs --release-version');
    evidence.app = { status: appPage.status, sameAsRoot: true };

    state.phase = 'page:fleet';
    const healthInPage = await inPageJson(page, '/health');
    assertEqual(healthInPage.status, 200, 'in-page /health status');
    assertEqual(healthInPage.body.version, evidence.page.metaVersion, 'in-page /health version vs page meta');
    const fleet = await inPageJson(page, '/fleet');
    assertEqual(fleet.status, 200, 'in-page /fleet status');
    assert(Array.isArray(fleet.body) && fleet.body.length >= 1, 'in-page /fleet is empty');
    const hubRow = fleet.body.find((device) => device.id === hubId);
    assert(hubRow, 'the hub is not in its own /fleet');
    assertEqual(hubRow.public_key, hubId, 'hub fleet row public_key');
    assertEqual(hubRow.online, true, 'hub fleet self row online (self presence)');
    assertEqual(healthInPage.body.online, health.online, 'in-page /health online vs boot /health online');
    evidence.fleet = {
      rows: fleet.body.map((device) => ({
        id: device.id,
        name: device.name ?? null,
        online: device.online,
        last_seen_ms: device.last_seen_ms
      })),
      hubRow: { id: hubRow.id, name: hubRow.name ?? null, online: hubRow.online },
      onlineCount: healthInPage.body.online,
      presenceView: healthInPage.body.features?.presence_view ?? null
    };

    // --- Device → Terminal → New session → pty marker ----------------------------------------
    state.phase = 'pty:device';
    const hubLabel = hubRow.name || hubId.slice(0, 8);
    let door = page.getByRole('button', { name: `Open ${hubLabel}`, exact: true });
    let doorUsed = `fleet card door "Open ${hubLabel}"`;
    if ((await door.count()) === 0) {
      door = page.getByRole('button', { name: /^Open / });
      doorUsed = 'first Open door on Overview (card or attention row)';
    }
    assert((await door.count()) > 0, 'the Overview page draws no door to open the hub machine');
    await door.first().click();
    await page.waitForFunction(
      () => window.location.hash.split('?')[0].startsWith('#device/'),
      null,
      { timeout: wait(10_000) }
    );
    const deviceHash = await page.evaluate(() => window.location.hash);
    assertEqual(deviceHash.split('?')[0], '#device/terminal', 'fleet door landing hash (Device → Terminal)');
    evidence.door = { used: doorUsed, hash: redact(deviceHash) };

    await page.locator('.device-page').first().waitFor({ state: 'visible', timeout: wait(15_000) });
    const terminalTab = page.locator('.device-tabs [data-destination="device/terminal"]');
    if ((await terminalTab.count()) > 0) await terminalTab.first().click();
    await page.locator('.terminal-page:not([hidden])').first().waitFor({ state: 'visible', timeout: wait(15_000) });

    state.phase = 'pty:new-session';
    const newSession = page.getByRole('button', { name: 'New session', exact: true }).first();
    await newSession.waitFor({ state: 'visible', timeout: wait(15_000) });
    const newSessionDisabled = await newSession.isDisabled();
    if (newSessionDisabled) {
      const title = await newSession.getAttribute('title');
      const deviceText = await page.locator('.device-page').innerText().catch(() => '');
      const offlineText = /offline/i.test(deviceText);
      throw new Error(
        `the real hub page disables New session (title: ${JSON.stringify(title)}): /fleet reports the hub row online=${hubRow.online}` +
          `${offlineText ? ' and the page draws the machine offline' : ''}. ` +
          `The page opens a session only on an online machine (health.online=${health.online}, ` +
          `presence_view=${health.features?.presence_view}); the gate does not bypass the page's offline check`
      );
    }
    await newSession.click();
    state.phase = 'pty:xterm';
    try {
      await page.locator('.term-host .xterm').first().waitFor({ state: 'visible', timeout: wait(20_000) });
    } catch (error) {
      const diagnosis = await pageDiagnosis(page);
      const rows = terminalAuditTail(dirs.data);
      throw new Error(
        `New session did not mount xterm: ${error.message.split('\n')[0]}; ` +
          `page says "${(diagnosis.alerts.join(' | ') || diagnosis.text || '').slice(0, 240)}"${terminalFailureHint(rows)}`
      );
    }
    await poll(
      () => readEvents(dirs.data).some((row) => row.event === 'begin' && row.tool === 'terminal.create'),
      { timeoutMs: wait(10_000), label: 'terminal.create audit begin on the hub' }
    );

    state.phase = 'pty:type-marker';
    const marker = `gate-device-marker-${randomBytes(3).toString('hex')}`;
    state.marker = marker;
    await page.locator('.term-host .xterm').first().click();
    await page.keyboard.type(marker, { delay: 15 });
    try {
      await page.waitForFunction(
        (value) => document.querySelector('.term-host .xterm-rows')?.textContent?.includes(value) ?? false,
        marker,
        { timeout: wait(20_000) }
      );
    } catch (error) {
      const diagnosis = await pageDiagnosis(page);
      const rows = terminalAuditTail(dirs.data);
      const xtermRows = await page.locator('.term-host .xterm-rows').first().textContent().catch(() => null);
      throw new Error(
        `xterm never showed the typed marker ${marker} (${error.message.split('\n')[0]}); ` +
          `xterm rows: ${JSON.stringify(tail(xtermRows ?? '', 240))}; page says "${(diagnosis.alerts.join(' | ') || diagnosis.text || '').slice(0, 240)}"` +
          terminalFailureHint(rows)
      );
    }
    await page.screenshot({ path: path.join(OUT, 'hub-device.png') }).catch(() => {});

    // Every call row the typed line produced must have settled before the audit read: each
    // observed call has its ingress (and the two creates/read pair rows) once its end and ingress
    // have landed. The one exception is the page's open `terminal.read`: its ingress is
    // `terminal.stream` (200) and it is still working while the SSE stream is attached, so its
    // end row arrives when the stream closes. Reading the log before a call's end lands would
    // turn a gate timing race into a false "missing end".
    state.phase = 'audit:settle';
    await poll(
      () => {
        const rows = readEvents(dirs.data);
        const writes = rows.filter((row) => row.event === 'begin' && row.tool === 'terminal.write');
        if (writes.length === 0) return false;
        const ends = rows.filter((row) => row.event === 'end');
        const ingress = rows.filter((row) => row.kind === 'entry_route');
        const calls = rows.filter((row) => row.event === 'begin' && row.call);
        return calls.every((call) => {
          const ended = ends.filter((row) => row.id === call.id).length === 1;
          const streamIngress = ingress.some((row) => row.route === 'terminal.stream' && row.trace === call.call);
          const openStreamRead = call.tool === 'terminal.read' && call.decision === 'allow' && streamIngress;
          return (ended || openStreamRead) && ingress.some((row) => row.trace === call.call);
        });
      },
      { timeoutMs: wait(10_000), label: 'terminal call ingress/pair settle' }
    );
    const rowsAfter = readEvents(dirs.data);
    const writeBegins = rowsAfter.filter((row) => row.event === 'begin' && row.tool === 'terminal.write');
    assert(writeBegins.length >= 1, 'typing the marker produced no terminal.write call in the hub audit log');
    const sessionId =
      (writeBegins.map((row) => /session=([A-Za-z0-9_.-]+)/.exec(row.args ?? '')?.[1]).find(Boolean)) ||
      rowsAfter.map((row) => /session=([A-Za-z0-9_.-]+)/.exec(row.args ?? '')?.[1]).find(Boolean) ||
      'unknown';
    state.sessionId = sessionId;
    evidence.pty = { marker, sessionId, session: sessionId, writeCount: writeBegins.length };

    // --- the audit reads: one ingress + one allow pair per call, trace shared -----------------
    state.phase = 'audit:one-to-one';
    const audit = checkHubAudit({ dataDir: dirs.data, hubId, marker, listeners, rows: rowsAfter });
    evidence.audit = audit;
    evidence.pty.trace = audit.create.trace;
    evidence.pty.create = audit.create;
    evidence.pty.txnBegin = audit.txnBegin;
    evidence.pty.resize = audit.resize;
    evidence.pty.writes = audit.writes;
    evidence.pty.openStreamReads = audit.openStreamReads;
    evidence.pty.xtermRowsTail = tail(
      (await page.locator('.term-host .xterm-rows').first().textContent().catch(() => '')) ?? '',
      400
    );

    // --- work transaction: one real Required non-terminal page action (Files upload) ----------
    // The page's B2b umbrella (src/terminalTxn.ts) creates a hidden pty on the first Required
    // no-session call, begins one persistent session transaction on it, and injects that txn id
    // into every Required no-session call. Opening the Files tab makes its `files.list` the first
    // such call; uploading a marker text file through `files.write` is the non-terminal action
    // that proves the umbrella beyond the pty. All of this is the real built page on the real hub
    // target; the uploaded file is removed again before the leg ends.
    state.phase = 'work:source';
    const workSource = checkPageUmbrellaSource();
    const workMarker = `gate-work-marker-${randomBytes(4).toString('hex')}`;
    const workName = `gate-work-${randomBytes(4).toString('hex')}.txt`;
    const workContent = `${workMarker}\n`;
    const uploadSourceDir = path.join(root, 'upload-src');
    mkdirSync(uploadSourceDir, { recursive: true });
    const uploadSource = path.join(uploadSourceDir, workName);
    writeFileSync(uploadSource, workContent);
    const uploadBytes = Buffer.byteLength(workContent);

    state.phase = 'work:files';
    const filesTab = page.locator('.device-tabs [data-destination="device/files"]');
    await filesTab.waitFor({ state: 'visible', timeout: wait(10_000) });
    await filesTab.click();
    await page.getByRole('heading', { name: 'Files', exact: true, level: 2 }).waitFor({ timeout: wait(15_000) });
    // The Files tab's mount reads its root with `files.list` — a Required no-session tool, so this
    // call is what lazily opens the hidden work session and begins the page's work transaction.
    // Wait for its allow pair, ingress and the page's own listing UI before touching the upload.
    await poll(
      () => {
        const rows = readEvents(dirs.data);
        return rows.some(
          (row) =>
            row.event === 'begin' &&
            row.tool === 'files.list' &&
            rows.some((end) => end.event === 'end' && end.id === row.id) &&
            rows.some((ingress) => ingress.kind === 'entry_route' && ingress.trace === row.call)
        );
      },
      { timeoutMs: wait(20_000), label: 'Files tab files.list allow pair settle' }
    );
    await page.locator('.files-summary .hint').first().waitFor({ state: 'visible', timeout: wait(15_000) });

    state.phase = 'work:upload';
    await page.locator('#files-upload').setInputFiles(uploadSource);
    await page
      .getByText(new RegExp(`^Uploaded ${workName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')} \\(`))
      .waitFor({ timeout: wait(20_000) });
    const uploadedButton = page.locator('ul.files-list button.files-name', { hasText: workName }).first();
    await uploadedButton.waitFor({ state: 'visible', timeout: wait(20_000) });
    const uploadedButtonText = (await uploadedButton.innerText()).trim();
    assert(
      uploadedButtonText.includes(workName),
      `the Files listing row does not name the upload: ${JSON.stringify(uploadedButtonText)}`
    );
    // The effect on the machine: the page's `files.write` put the exact marker bytes in the
    // device's files root. Prove it on disk, then remove it so the fixture ends as it began.
    const uploadedOnDisk = walkFiles(dirs.data).filter((file) => path.basename(file) === workName);
    assertEqual(uploadedOnDisk.length, 1, `uploaded file ${workName} on the hub files root`);
    const uploadedRel = uploadedOnDisk[0];
    const uploadedPath = path.join(dirs.data, uploadedRel);
    assertEqual(readFileSync(uploadedPath, 'utf8'), workContent, 'uploaded file content on the device files root');
    rmSync(uploadedPath);
    assert(!existsSync(uploadedPath), 'the uploaded file was not removed during cleanup');
    assert(
      walkFiles(dirs.data).filter((file) => path.basename(file) === workName).length === 0,
      'the uploaded file is still under the hub data dir after cleanup'
    );

    state.phase = 'work:hidden-ui';
    // The hidden session's id comes from the page's own calls: the hidden `terminal.create` answer
    // and the work `txn.begin` request's `session` argument must agree.
    await poll(
      () => {
        const txnCall = listeners.mcpCalls.find(
          (call) => call.tool === 'txn.begin' && call.args.purpose === PAGE_TXN_PURPOSE
        );
        return txnCall !== undefined && txnCall.args.session !== null && txnCall.response !== undefined;
      },
      { timeoutMs: wait(10_000), label: 'captured hidden work txn.begin call' }
    );
    const workTxnCall = listeners.mcpCalls.find(
      (call) => call.tool === 'txn.begin' && call.args.purpose === PAGE_TXN_PURPOSE
    );
    const hiddenCreateCall = listeners.mcpCalls.find(
      (call) => call.tool === 'terminal.create' && call.args.goal === PAGE_TXN_SESSION_GOAL
    );
    assert(hiddenCreateCall, `no captured /mcp terminal.create request carried the hidden-session goal (${PAGE_TXN_SESSION_GOAL})`);
    assert(hiddenCreateCall.answer?.id, `the captured hidden terminal.create answer did not name its session: ${JSON.stringify(hiddenCreateCall.answer ?? null)}`);
    const hiddenSessionId = hiddenCreateCall.answer.id;
    assertEqual(hiddenSessionId, workTxnCall.args.session, 'hidden terminal.create answer session id vs work txn.begin request session');
    assert(
      hiddenSessionId !== sessionId,
      `the hidden work session id ${hiddenSessionId} equals the operator session id ${sessionId}`
    );

    // The device lists every session, the hidden one included; the page filters it out of its own
    // surfaces. Prove the filter was exercised: a raw `terminal.list` answer after the hidden
    // session exists names it, while the page's tabs, card and Sessions dialog do not.
    const terminalTab2 = page.locator('.device-tabs [data-destination="device/terminal"]');
    await terminalTab2.click();
    await page.locator('.terminal-page:not([hidden])').first().waitFor({ state: 'visible', timeout: wait(15_000) });
    const rawListedCalls = () =>
      listeners.mcpCalls.filter(
        (call) =>
          call.tool === 'terminal.list' &&
          call.answer &&
          Array.isArray(call.answer.ids) &&
          call.answer.ids.includes(hiddenSessionId)
      );
    let listedHidden;
    try {
      listedHidden = await poll(
        async () => {
          const calls = rawListedCalls();
          return calls.length > 0 ? calls : null;
        },
        { timeoutMs: wait(6000), label: 'raw terminal.list naming the hidden work session' }
      );
    } catch {
      // The list read on tab visibility can race the dialog; the card's Refresh asks it again.
      const refresh = page
        .locator('.terminal-page:not([hidden])')
        .getByRole('button', { name: 'Refresh', exact: true })
        .first();
      if ((await refresh.count()) > 0) await refresh.click().catch(() => {});
      listedHidden = await poll(
        async () => {
          const calls = rawListedCalls();
          return calls.length > 0 ? calls : null;
        },
        { timeoutMs: wait(10_000), label: 'raw terminal.list naming the hidden work session (after Refresh)' }
      );
    }
    assert(
      listedHidden.length > 0,
      'the device never listed the hidden work session in a captured terminal.list answer: the page filter was not exercised'
    );
    const listedGoals = listedHidden.flatMap((call) => call.answer.goals ?? []);
    assert(
      listedGoals.includes(PAGE_TXN_SESSION_GOAL),
      `the raw terminal.list answer naming the hidden session did not carry its goal: ${JSON.stringify(listedGoals)}`
    );
    const tabSessions = await page
      .locator('.tab-main .tab-session')
      .evaluateAll((nodes) => nodes.map((node) => node.getAttribute('title') ?? ''));
    assert(
      tabSessions.includes(sessionId),
      `the operator session ${sessionId} is not drawn in the terminal tabs: ${JSON.stringify(tabSessions)}`
    );
    assert(
      !tabSessions.includes(hiddenSessionId),
      `the hidden work session ${hiddenSessionId} was attached as a terminal tab: ${JSON.stringify(tabSessions)}`
    );
    const cardGoals = await page.locator('.session-card-goal-text').allTextContents();
    assert(
      !cardGoals.some((goal) => goal.includes(PAGE_TXN_SESSION_GOAL)),
      'the session card rendered the hidden work session goal'
    );
    // Sessions dialog: the page's own list, filtered from `terminal.list`; it must not draw the
    // hidden session or its goal. (In the observed run the dialog drew the operator session's row
    // and omitted the hidden one; `sessionsDialogText` records what it drew.)
    await page.locator('.session-menu > summary').click();
    await page.locator('.session-menu').getByRole('button', { name: /^Sessions(?: \(\d+\))?$/ }).click();
    const sessionsDialog = page.getByRole('dialog', { name: 'Sessions on this machine', exact: true });
    await sessionsDialog.waitFor({ state: 'visible', timeout: wait(10_000) });
    // The page's Modal claims the modal stack in a follow-up render (`aria-modal="true"`); an Escape
    // pressed on first paint is ignored while another owner is still top. Wait for the page's own
    // signal that this dialog owns the stack, then close it (Escape; the Close control as fallback).
    await page
      .locator('.modal[role="dialog"][aria-modal="true"][aria-label="Sessions on this machine"]')
      .waitFor({ state: 'visible', timeout: wait(10_000) });
    const dialogText = (await sessionsDialog.innerText()).trim();
    assert(
      !dialogText.includes(hiddenSessionId),
      `the Sessions dialog exposed the hidden work session ${hiddenSessionId}`
    );
    assert(!dialogText.includes(PAGE_TXN_SESSION_GOAL), 'the Sessions dialog exposed the hidden work session goal');
    await page.keyboard.press('Escape');
    try {
      await sessionsDialog.waitFor({ state: 'detached', timeout: wait(4000) });
    } catch {
      await sessionsDialog.getByRole('button', { name: 'Close', exact: true }).last().click();
      await sessionsDialog.waitFor({ state: 'detached', timeout: wait(6000) });
    }
    await page.getByRole('dialog').waitFor({ state: 'detached', timeout: wait(6000) });
    const workUi = {
      hiddenSessionId,
      rawTerminalListListedHidden: true,
      rawTerminalListCallsNamingHidden: listedHidden.length,
      rawTerminalListGoalsCarried: listedGoals.length,
      tabSessions,
      cardGoals: cardGoals.map((goal) => goal.slice(0, 120)),
      sessionsDialogText: tail(dialogText, 160),
      sessionsDialogExposedHidden: false
    };

    state.phase = 'work:settle';
    await poll(
      () => {
        const rows = readEvents(dirs.data);
        const calls = rows.filter((row) => row.event === 'begin' && row.call);
        if (!calls.some((row) => row.tool === 'files.write')) return false;
        if (!calls.some((row) => row.tool === 'txn.begin' && (row.args ?? '').includes(`purpose=${PAGE_TXN_PURPOSE}`))) return false;
        if (listeners.mcpCalls.some((call) => call.response === undefined)) return false;
        const ends = rows.filter((row) => row.event === 'end');
        const ingress = rows.filter((row) => row.kind === 'entry_route');
        return calls.every((call) => {
          const ended = ends.filter((row) => row.id === call.id).length === 1;
          const openRead =
            call.tool === 'terminal.read' &&
            call.decision === 'allow' &&
            ingress.some((row) => row.route === 'terminal.stream' && row.trace === call.call);
          return (ended || openRead) && ingress.some((row) => row.trace === call.call);
        });
      },
      { timeoutMs: wait(20_000), label: 'work-txn call rows settle' }
    );
    await sleep(wait(250));
    const rowsWork = readEvents(dirs.data);
    state.phase = 'work:audit';
    const workAudit = checkWorkAudit({
      hubId,
      listeners,
      rows: rowsWork,
      visible: audit,
      visibleSessionId: sessionId,
      work: {
        goal: PAGE_TXN_SESSION_GOAL,
        purpose: PAGE_TXN_PURPOSE,
        requiredTools: PAGE_REQUIRED_NO_SESSION_TOOLS,
        uploadName: workName,
        marker: workMarker
      }
    });
    evidence.workAudit = workAudit;
    evidence.workTxn = {
      source: workSource,
      purpose: PAGE_TXN_PURPOSE,
      goal: PAGE_TXN_SESSION_GOAL,
      sessionId: workAudit.work.sessionId,
      txnId: workAudit.work.txnId,
      create: workAudit.creates.hidden,
      txnBegin: workAudit.txnBegins.work,
      order: workAudit.order,
      rawTerminalList: workAudit.rawTerminalList,
      ui: workUi,
      cleanup: { uploadedFileRemoved: true }
    };
    evidence.nonTerminal = {
      action: 'Files tab upload → files.write (base64 marker text file) on the real hub target',
      tool: 'files.write',
      file: {
        name: workName,
        marker: workMarker,
        bytes: uploadBytes,
        onDisk: uploadedRel,
        listedRow: uploadedButtonText.slice(0, 120),
        contentMatches: true,
        cleanedUp: true
      },
      calls: workAudit.nonTerminal,
      listingCalls: workAudit.nonTerminal.filter((call) => call.tool === 'files.list').length,
      writeCalls: workAudit.nonTerminal.filter((call) => call.tool === 'files.write').length
    };

    // `/audit` (the hub index the page reads): the `mcp` rows for these traces, caller console.
    state.phase = 'audit:index';
    const auditWindow = await inPageJson(page, '/audit?limit=200');
    assertEqual(auditWindow.status, 200, 'in-page /audit status');
    assert(Array.isArray(auditWindow.body), 'in-page /audit is not an array');
    const indexRows = auditWindow.body;
    const mcpRows = indexRows.filter((row) => row.kind === 'mcp' && typeof row.trace === 'string');
    const createIndexRow = mcpRows.find((row) => row.trace === audit.create.trace);
    assert(createIndexRow, `no /audit mcp row for the terminal.create trace ${audit.create.trace}`);
    assertEqual(createIndexRow.device_id, hubId, '/audit mcp row device_id');
    assertEqual(createIndexRow.tool, 'terminal.create', '/audit mcp row tool');
    assertEqual(createIndexRow.status, 200, '/audit mcp row status');
    assertEqual(createIndexRow.caller, 'console', '/audit mcp row caller');
    assert(!createIndexRow.token_id, '/audit mcp row carries a token_id for a page call');
    for (const write of audit.writes) {
      const indexRow = mcpRows.find((row) => row.trace === write.trace);
      assert(indexRow, `no /audit mcp row for terminal.write trace ${write.trace}`);
      assertEqual(indexRow.device_id, hubId, 'terminal.write /audit mcp row device_id');
      assertEqual(indexRow.tool, 'terminal.write', 'terminal.write /audit mcp row tool');
      assertEqual(indexRow.status, 200, 'terminal.write /audit mcp row status');
      assertEqual(indexRow.caller, 'console', 'terminal.write /audit mcp row caller');
    }
    const txnIndexRow = mcpRows.find((row) => row.trace === audit.txnBegin.trace);
    assert(txnIndexRow, `no /audit mcp row for the txn.begin trace ${audit.txnBegin.trace}`);
    assertEqual(txnIndexRow.device_id, hubId, 'txn.begin /audit mcp row device_id');
    assertEqual(txnIndexRow.tool, 'txn.begin', 'txn.begin /audit mcp row tool');
    assertEqual(txnIndexRow.status, 200, 'txn.begin /audit mcp row status');
    assertEqual(txnIndexRow.caller, 'console', 'txn.begin /audit mcp row caller');
    // The page's hidden work session and its page-work transaction are ordinary console calls in
    // the hub index too: the hidden `terminal.create`, the work `txn.begin`, and every Required
    // non-terminal call the umbrella tagged. They must be caller console, device hub, 200, and
    // carry no token_id (the page principal, not a token).
    const assertConsoleIndexRow = (trace, tool, what) => {
      const indexRow = mcpRows.find((row) => row.trace === trace);
      assert(indexRow, `no /audit mcp row for ${what} trace ${trace}`);
      assertEqual(indexRow.device_id, hubId, `${what} /audit mcp row device_id`);
      assertEqual(indexRow.tool, tool, `${what} /audit mcp row tool`);
      assertEqual(indexRow.status, 200, `${what} /audit mcp row status`);
      assertEqual(indexRow.caller, 'console', `${what} /audit mcp row caller`);
      assert(!indexRow.token_id, `${what} /audit mcp row carries a token_id for a page call`);
      return indexRow;
    };
    const hiddenCreateIndexRow = assertConsoleIndexRow(
      workAudit.creates.hidden.trace,
      'terminal.create',
      'hidden work-session terminal.create'
    );
    const workTxnIndexRow = assertConsoleIndexRow(
      workAudit.txnBegins.work.trace,
      'txn.begin',
      'page-work txn.begin'
    );
    const nonTerminalIndexRows = workAudit.nonTerminal.map((call) => {
      const indexRow = assertConsoleIndexRow(call.trace, call.tool, `non-terminal ${call.tool}`);
      return { tool: call.tool, trace: call.trace, status: indexRow.status, caller: indexRow.caller, device_id: indexRow.device_id };
    });
    const forbiddenIndex = indexRows.filter(
      (row) => row.kind === 'entry_route' || row.kind === 'denied' || (row.kind === 'mcp' && row.caller !== 'console')
    );
    assert(
      forbiddenIndex.length === 0,
      `the hub audit index holds unexpected row(s): ${forbiddenIndex.slice(0, 5).map((row) => `${row.kind}/${row.tool}/${row.caller}`).join(', ')}`
    );
    evidence.auditIndex = {
      rows: indexRows.length,
      mcpRows: mcpRows.length,
      create: { trace: createIndexRow.trace, tool: createIndexRow.tool, status: createIndexRow.status, caller: createIndexRow.caller },
      txnBegin: { trace: txnIndexRow.trace, tool: txnIndexRow.tool, status: txnIndexRow.status, caller: txnIndexRow.caller },
      writeTraces: audit.writes.map((write) => write.trace),
      hiddenCreate: {
        trace: hiddenCreateIndexRow.trace,
        tool: hiddenCreateIndexRow.tool,
        status: hiddenCreateIndexRow.status,
        caller: hiddenCreateIndexRow.caller
      },
      workTxn: { trace: workTxnIndexRow.trace, tool: workTxnIndexRow.tool, status: workTxnIndexRow.status, caller: workTxnIndexRow.caller },
      nonTerminal: nonTerminalIndexRows
    };

    // --- principal order: /health advertises assertions, the page mints, every /mcp has the credential
    // The real hub order this gate expects: the page reads `/health` (`features.assertion === 1`),
    // mints at `/principal/assertion`, and the first `/mcp` (and every one after) carries the
    // principal credential. A credential-less `/mcp` 401 is a page race, not a gate detail: it is
    // recorded here and fails the leg (assertPageErrors rejects the unexpected 401 as well).
    state.phase = 'principal:order';
    const assertionPosts = listeners.requests.filter(
      (request) => request.method === 'POST' && request.path === '/principal/assertion'
    );
    const healthRequests = listeners.requests.filter(
      (request) => request.method === 'GET' && request.path === '/health'
    );
    const mcpPosts = listeners.mcpCalls;
    assert(healthRequests.length >= 1, 'the page never read /health on the hub (it cannot learn features.assertion)');
    assert(assertionPosts.length >= 1, 'the page never asked /principal/assertion on an assertion-capable hub');
    assert(mcpPosts.length >= 1, 'the page made no /mcp call');
    const credentialLessMcp = mcpPosts.filter((call) => !call.credential);
    const mcp401s = listeners.badResponses.filter((row) => row.method === 'POST' && row.path === '/mcp' && row.status === 401);
    const firstHealth = healthRequests[0].at;
    const firstAssertion = assertionPosts[0].at;
    const firstMcp = mcpPosts[0].at;
    evidence.principal = {
      assertionCapability: health.features?.assertion ?? null,
      healthReads: healthRequests.length,
      assertionPosts: assertionPosts.length,
      mcpPosts: mcpPosts.length,
      credentialLessMcpPosts: credentialLessMcp.length,
      credentialLessMcp: credentialLessMcp.map((call) => ({
        at: new Date(call.at).toISOString(),
        tool: call.tool ?? null
      })),
      mcp401s: mcp401s.map((row) => new Date(row.at).toISOString()),
      firstHealthAt: new Date(firstHealth).toISOString(),
      firstAssertionAt: new Date(firstAssertion).toISOString(),
      firstMcpAt: new Date(firstMcp).toISOString(),
      firstMcpCredentialAttached: mcpPosts[0].credential,
      order: '/health -> /principal/assertion -> first /mcp with credential',
      mintsPerMcpPost: Number((assertionPosts.length / mcpPosts.length).toFixed(2)),
      // The full boot order, so a residual first-load race is reported as the page's own request
      // sequence (not inferred from counts).
      bootRequests: listeners.requests.slice(0, 24).map((row) => ({
        at: new Date(row.at).toISOString(),
        method: row.method,
        path: row.path + (row.search ?? '')
      })),
      mcpTimeline: mcpPosts.map((call) => ({
        at: new Date(call.at).toISOString(),
        tool: call.tool ?? null,
        credential: call.credential
      }))
    };
    if (credentialLessMcp.length > 0) {
      const diagnosis = await pageDiagnosis(page);
      const firstBare = credentialLessMcp[0];
      throw new Error(
        `the page sent ${credentialLessMcp.length} of ${mcpPosts.length} /mcp request(s) without the principal credential ` +
          `(${credentialLessMcp.map((call) => call.tool ?? '?').join(', ')}; first at ${new Date(firstBare.at).toISOString()}); ` +
          `401 /mcp answer(s): ${mcp401s.length}; page alerts: ${diagnosis.alerts.join(' | ') || 'none'} — ` +
          `an assertion-capable hub expects /health then /principal/assertion before the first /mcp and the credential on every call`
      );
    }
    assert(
      firstHealth <= firstAssertion,
      `the page's first /principal/assertion (${new Date(firstAssertion).toISOString()}) preceded its first /health (${new Date(firstHealth).toISOString()})`
    );
    assert(
      firstAssertion <= firstMcp,
      `the page's first /mcp (${new Date(firstMcp).toISOString()}) preceded its first /principal/assertion (${new Date(firstAssertion).toISOString()})`
    );

    // --- no console: processes, args, channel requests ---------------------------------------
    state.phase = 'no-console';
    const consoleScan = scanConsole();
    assert(
      consoleScan.consoleProcesses.length === 0,
      `console process(es) running: ${consoleScan.consoleProcesses.map((row) => `pid ${row.pid}`).join(', ')}`
    );
    assert(
      consoleScan.flagProcesses.length === 0,
      `process(es) carry a console-link flag: ${consoleScan.flagProcesses.map((row) => `pid ${row.pid}`).join(', ')}`
    );
    const channelRequests = listeners.requests.filter((request) => /^\/devices\/[^/]+\/channel$/.test(request.path));
    assert(channelRequests.length === 0, `the page requested the retired device channel ${channelRequests.length}x`);
    const consoleRequests = listeners.requests.filter(
      (request) => /^\/console(\/|$)/.test(request.path) || request.path.startsWith('/ops/')
    );
    assert(consoleRequests.length === 0, `the page requested console-only path(s): ${consoleRequests.map((r) => r.path).join(', ')}`);
    for (const flag of ['--console-url', '--console-token-file']) {
      assert(!hubArgs.includes(flag), `hub args carry ${flag}`);
    }
    evidence.noConsole = {
      consoleProcesses: 0,
      consoleFlagProcesses: 0,
      mentionedByOtherProcesses: consoleScan.mentions.length,
      hubArgsConsoleFlags: false,
      channelRequests: 0,
      consolePathRequests: 0,
      sessionsJsonFiles: 0,
      entrySessionsHashOnly: true
    };

    state.phase = 'page:errors';
    assertPageErrors(listeners, expectedBadFor('hub'));
    evidence.expectedRefusals = listeners.badResponses.map((entry) => `${entry.status} ${entry.path}`);

    state.phase = 'no-console:files';
    const allFiles = walkFiles(dirs.data);
    assert(!allFiles.includes('sessions.json'), 'sessions.json exists under the hub data dir');
    assert(allFiles.filter((file) => path.basename(file) === 'sessions.json').length === 0, 'a sessions.json exists under the hub data dir');
    // C5e / task-44: the hub fixture must not carry a node's deployment link or boot credential,
    // no entry-sessions backup, and no console field in its role. Explicit assertions here (the
    // earlier role check only covered the raw role text), recorded in noConsole evidence.
    const roleDocOnDisk = JSON.parse(readFileSync(path.join(dirs.data, 'role.json'), 'utf8'));
    const hubConsole = hubConsoleLinkFindings(allFiles, roleDocOnDisk);
    assert(
      hubConsole.presentConsoleFiles.length === 0,
      `hub data holds node console-link file(s): ${hubConsole.presentConsoleFiles.join(', ')}`
    );
    assert(
      hubConsole.entrySessionBaks.length === 0,
      `hub data holds entry-sessions backup file(s): ${hubConsole.entrySessionBaks.join(', ')}`
    );
    assert(
      hubConsole.roleConsoleFields.length === 0,
      `hub role.json names console field(s): ${hubConsole.roleConsoleFields.join(', ')}`
    );
    assert(!hubConsole.roleTextNamesConsole, 'hub role.json names a console endpoint anywhere');
    evidence.noConsole.consoleLinkFilesAbsent = hubConsole.bannedFiles;
    evidence.noConsole.consoleLinkFilesPresent = hubConsole.presentConsoleFiles;
    evidence.noConsole.entrySessionsBakAbsent = true;
    evidence.noConsole.roleConsoleFieldsAbsent = ['console', 'console_url', 'console_token_file'];
    evidence.dataFiles = allFiles;

    evidence.passed = true;
    evidence.phaseLog = state.phase;
    return { passed: true, evidence, state };
  } catch (error) {
    const failure = await captureFailure({ state, page, listeners: state.listeners, error, dirs });
    return { passed: false, failure, evidence };
  } finally {
    if (browser) await browser.close().catch(() => {});
    if (child) await stopChild(child);
    if (state.listeners) {
      try {
        const hubLog = path.join(dirs.logs, 'hub.log');
        if (existsSync(hubLog)) writeFileSync(path.join(OUT, 'hub.log'), redact(readFileSync(hubLog, 'utf8')));
      } catch {
        /* the log is a convenience */
      }
    }
    if (!KEEP) {
      try {
        rmSync(root, { recursive: true, force: true });
      } catch {
        /* best effort */
      }
    }
  }
}

/**
 * The hub leg's audit assertions: exactly one ingress + one allow begin/end pair per observed
 * terminal call, trace shared, no duplicate row, create's ingress is `mcp.proxy` to the hub.
 *
 * The page's session transaction (B2 page-txn lane, d81cdfaa) is part of the observed shape:
 * after `terminal.create`, one `txn.begin` (purpose `the operator's terminal session`) opens the
 * session's working transaction; its end names it (`outcome:"started"`, `txn`) and every
 * `terminal.write`/`terminal.resize` begin carries that same `txn` id. `txn.begin` itself is one
 * more `/mcp` call, so it gets the same one mcp.proxy ingress + one allow pair on its shared trace.
 *
 * The page keeps its SSE stream attached through the pty leg, so one `terminal.read` begin is
 * still working when this reads the log: its ingress row is `terminal.stream` (200, hub, same
 * trace) and its end row arrives when the stream closes (session close). It is recorded as
 * `openStreamReads`; every other observed call begin must have exactly one end, and no begin or
 * end may be duplicated. That is the only begin-without-end allowance, and it still requires the
 * one ingress row on the shared trace.
 */
function checkHubAudit({ dataDir, hubId, marker, listeners, rows }) {
  const ingress = rows.filter((row) => row.kind === 'entry_route');
  const begins = rows.filter((row) => row.event === 'begin');
  const ends = rows.filter((row) => row.event === 'end');
  const ingressByTrace = new Map();
  for (const row of ingress) {
    assert(HEX32.test(row.trace ?? ''), `entry_route trace is not 32 hex: ${JSON.stringify(row.trace)}`);
    assert(!ingressByTrace.has(row.trace), `duplicate entry_route row for trace ${row.trace}`);
    ingressByTrace.set(row.trace, row);
  }
  for (const row of begins) {
    if (row.call !== undefined) assert(HEX32.test(row.call), `target begin call is not 32 hex: ${JSON.stringify(row.call)}`);
  }
  const callTraceSet = new Set(begins.map((row) => row.call).filter(Boolean));
  for (const row of ingress) {
    if (row.route !== 'mcp.proxy') continue;
    assert(callTraceSet.has(row.trace), `mcp.proxy ingress trace ${row.trace} has no target begin pair`);
  }
  // The marker echo arrives through the hub's terminal stream route (S2), not a poll: at least
  // one `terminal.stream` ingress row, on the hub self target, 200, and paired with a begin.
  const streamIngress = ingress.filter((row) => row.route === 'terminal.stream');
  assert(streamIngress.length >= 1, 'no terminal.stream ingress row: the xterm echo did not arrive through the hub terminal stream route');
  for (const row of streamIngress) {
    assertEqual(row.status, 200, `terminal.stream ingress status (trace ${row.trace})`);
    assertEqual(row.target, hubId, `terminal.stream ingress target (trace ${row.trace})`);
    assert(callTraceSet.has(row.trace), `terminal.stream ingress trace ${row.trace} has no target begin pair`);
  }
  const pairFor = (trace) => {
    const matchingIngress = ingress.filter((row) => row.trace === trace);
    assertEqual(matchingIngress.length, 1, `entry_route ingress row count for trace ${trace}`);
    const matchingBegins = begins.filter((row) => row.call === trace);
    assertEqual(matchingBegins.length, 1, `target begin row count for trace ${trace}`);
    const begin = matchingBegins[0];
    const matchingEnds = ends.filter((row) => row.id === begin.id);
    assertEqual(matchingEnds.length, 1, `target end row count for id ${begin.id} (trace ${trace})`);
    assert(
      !begins.some((row) => row !== begin && row.id === begin.id),
      `duplicate target begin id ${begin.id}`
    );
    return { ingress: matchingIngress[0], begin, end: matchingEnds[0] };
  };

  const createBegins = begins.filter((row) => row.tool === 'terminal.create');
  assertEqual(createBegins.length, 1, 'terminal.create begin row count');
  const createTrace = createBegins[0].call;
  assert(HEX32.test(createTrace), 'terminal.create begin has no 32-hex trace');
  const create = pairFor(createTrace);
  assertEqual(create.ingress.route, 'mcp.proxy', 'terminal.create ingress route');
  assertEqual(create.ingress.target, hubId, 'terminal.create ingress target (hub self)');
  assertEqual(create.ingress.status, 200, 'terminal.create ingress status');
  assert(Number.isInteger(create.ingress.bytes) && create.ingress.bytes > 0, 'terminal.create ingress bytes is not a positive integer');
  assertEqual(create.begin.decision, 'allow', 'terminal.create begin decision');
  assertEqual(create.begin.tool, 'terminal.create', 'terminal.create begin tool');
  assertEqual(create.begin.transport, 'mesh', 'terminal.create begin transport (hub self target)');
  assertEqual(create.end.ok, true, 'terminal.create end ok');
  assertEqual(create.end.id, create.begin.id, 'terminal.create end id vs begin id');
  const createResponses = listeners.responseBodies.filter((entry) => entry.tool === 'terminal.create');
  if (createResponses.length > 0) {
    assert(
      createResponses.some((entry) => entry.status === 200 && entry.bytes === create.ingress.bytes),
      `terminal.create ingress bytes ${create.ingress.bytes} matches no captured /mcp answer (${createResponses
        .map((entry) => entry.bytes)
        .join(', ')})`
    );
  }

  // The session transaction bracket. A refused or absent txn.begin is a product failure (the
  // writes would be `session_required`), never an acceptable shape for a working pty.
  const txnBegins = begins.filter((row) => row.tool === 'txn.begin');
  assertEqual(txnBegins.length, 1, 'txn.begin begin row count');
  const txnRow = txnBegins[0];
  const txnTrace = txnRow.call;
  assert(HEX32.test(txnTrace), 'txn.begin begin has no 32-hex trace');
  const txn = pairFor(txnTrace);
  assertEqual(txn.ingress.route, 'mcp.proxy', 'txn.begin ingress route');
  assertEqual(txn.ingress.target, hubId, 'txn.begin ingress target (hub self)');
  assertEqual(txn.ingress.status, 200, 'txn.begin ingress status');
  assert(Number.isInteger(txn.ingress.bytes) && txn.ingress.bytes > 0, 'txn.begin ingress bytes is not a positive integer');
  assertEqual(txn.begin.decision, 'allow', 'txn.begin begin decision');
  assertEqual(txn.begin.tool, 'txn.begin', 'txn.begin begin tool');
  assertEqual(txn.begin.transport, 'mesh', 'txn.begin begin transport (hub self target)');
  assertEqual(txn.end.ok, true, 'txn.begin end ok');
  assertEqual(txn.end.id, txn.begin.id, 'txn.begin end id vs begin id');
  assert(typeof txn.end.txn === 'string' && txn.end.txn.length > 0, 'txn.begin end does not name the started transaction');
  assertEqual(txn.end.outcome, 'started', 'txn.begin end outcome');
  assert(
    /purpose=the operator's terminal session/.test(txn.begin.args ?? ''),
    `txn.begin args do not name the operator's terminal session: ${JSON.stringify(txn.begin.args)}`
  );
  assert(create.begin.id < txn.begin.id, `txn.begin (id ${txn.begin.id}) must follow terminal.create (id ${create.begin.id})`);

  const writeBegins = begins.filter((row) => row.tool === 'terminal.write');
  assert(writeBegins.length >= 1, 'no terminal.write calls observed after typing the marker');
  const writes = writeBegins.map((begin) => {
    const trace = begin.call;
    assert(HEX32.test(trace), 'terminal.write begin has no 32-hex trace');
    const pair = pairFor(trace);
    assertEqual(pair.ingress.route, 'mcp.proxy', 'terminal.write ingress route');
    assertEqual(pair.ingress.target, hubId, 'terminal.write ingress target (hub self)');
    assertEqual(pair.ingress.status, 200, 'terminal.write ingress status');
    assert(Number.isInteger(pair.ingress.bytes) && pair.ingress.bytes > 0, 'terminal.write ingress bytes is not a positive integer');
    assertEqual(pair.begin.decision, 'allow', `terminal.write begin decision (trace ${trace})`);
    assertEqual(pair.begin.transport, 'mesh', `terminal.write begin transport (trace ${trace})`);
    assertEqual(pair.end.ok, true, `terminal.write end ok (trace ${trace})`);
    assertEqual(pair.begin.txn, txn.end.txn, `terminal.write begin rode the session transaction (trace ${trace})`);
    assert(txn.begin.id < pair.begin.id, `terminal.write (id ${pair.begin.id}) must follow txn.begin (id ${txn.begin.id})`);
    return {
      trace,
      txn: pair.begin.txn ?? null,
      ingress: { route: pair.ingress.route, target: pair.ingress.target, status: pair.ingress.status, bytes: pair.ingress.bytes },
      begin: {
        id: pair.begin.id,
        decision: pair.begin.decision,
        tool: pair.begin.tool,
        transport: pair.begin.transport,
        txn: pair.begin.txn ?? null
      },
      end: { id: pair.end.id, ok: pair.end.ok, txn: pair.end.txn ?? null }
    };
  });

  // The fit's resize is a working call in the same transaction (the pty opened, resized, typed).
  const resizeBegins = begins.filter((row) => row.tool === 'terminal.resize');
  assert(resizeBegins.length >= 1, 'no terminal.resize calls observed after the session opened');
  const resizes = resizeBegins.map((begin) => {
    const trace = begin.call;
    assert(HEX32.test(trace), 'terminal.resize begin has no 32-hex trace');
    const pair = pairFor(trace);
    assertEqual(pair.ingress.route, 'mcp.proxy', 'terminal.resize ingress route');
    assertEqual(pair.ingress.target, hubId, 'terminal.resize ingress target (hub self)');
    assertEqual(pair.ingress.status, 200, 'terminal.resize ingress status');
    assert(Number.isInteger(pair.ingress.bytes) && pair.ingress.bytes > 0, 'terminal.resize ingress bytes is not a positive integer');
    assertEqual(pair.begin.decision, 'allow', `terminal.resize begin decision (trace ${trace})`);
    assertEqual(pair.begin.transport, 'mesh', `terminal.resize begin transport (trace ${trace})`);
    assertEqual(pair.end.ok, true, `terminal.resize end ok (trace ${trace})`);
    assertEqual(pair.begin.txn, txn.end.txn, `terminal.resize begin rode the session transaction (trace ${trace})`);
    assert(txn.begin.id < pair.begin.id, `terminal.resize (id ${pair.begin.id}) must follow txn.begin (id ${txn.begin.id})`);
    return {
      trace,
      txn: pair.begin.txn ?? null,
      ingress: { route: pair.ingress.route, target: pair.ingress.target, status: pair.ingress.status, bytes: pair.ingress.bytes },
      begin: { id: pair.begin.id, decision: pair.begin.decision, tool: pair.begin.tool, transport: pair.begin.transport, txn: pair.begin.txn ?? null },
      end: { id: pair.end.id, ok: pair.end.ok, txn: pair.end.txn ?? null }
    };
  });

  // One-to-one for every observed call, with the single honest allowance: the page's open
  // `terminal.read` whose ingress is `terminal.stream` is still working while the stream is
  // attached (its end arrives on close). Lifecycle begins without a `call` (hub.designate) are
  // not calls and are skipped; every call begin must have its ingress and exactly one end unless
  // it is that open stream read.
  const openStreamReads = [];
  const beginsByTool = {};
  for (const begin of begins) {
    beginsByTool[begin.tool] = (beginsByTool[begin.tool] ?? 0) + 1;
    if (!begin.call) continue;
    assert(
      ingressByTrace.has(begin.call),
      `call begin id ${begin.id} (${begin.tool}, trace ${begin.call}) has no entry_route ingress row`
    );
    const matchingEnds = ends.filter((row) => row.id === begin.id);
    assert(matchingEnds.length <= 1, `duplicate target end rows for call id ${begin.id} (${matchingEnds.length})`);
    if (matchingEnds.length === 1) continue;
    const streamRows = ingress.filter((row) => row.route === 'terminal.stream' && row.trace === begin.call);
    if (begin.tool === 'terminal.read' && begin.decision === 'allow' && streamRows.length === 1) {
      const streamRow = streamRows[0];
      assertEqual(streamRow.target, hubId, `open stream read ingress target (trace ${begin.call})`);
      assertEqual(streamRow.status, 200, `open stream read ingress status (trace ${begin.call})`);
      assert(
        Number.isInteger(streamRow.bytes) && streamRow.bytes >= 0,
        `open stream read ingress bytes is not a non-negative integer (trace ${begin.call})`
      );
      openStreamReads.push({
        id: begin.id,
        trace: begin.call,
        tool: begin.tool,
        args: begin.args ?? null,
        ingress: { route: streamRow.route, target: streamRow.target, status: streamRow.status, bytes: streamRow.bytes },
        end: 'open while the page terminal.stream is attached; the end row arrives when the stream closes'
      });
      continue;
    }
    throw new Error(
      `target begin id ${begin.id} (${begin.tool}, trace ${begin.call}) has no end row and is not an open terminal.stream read`
    );
  }
  if (openStreamReads.length > 1) {
    throw new Error(`more than one open terminal.stream read at audit read: ${openStreamReads.map((row) => row.trace).join(', ')}`);
  }

  return {
    marker,
    ingressRows: ingress.length,
    beginRows: begins.length,
    endRows: ends.length,
    beginsByTool,
    traceShared: true,
    duplicateRows: 0,
    create: {
      trace: createTrace,
      ingress: {
        route: create.ingress.route,
        target: create.ingress.target,
        status: create.ingress.status,
        bytes: create.ingress.bytes
      },
      begin: {
        id: create.begin.id,
        decision: create.begin.decision,
        tool: create.begin.tool,
        transport: create.begin.transport,
        bootstrap: create.begin.bootstrap ?? null
      },
      end: { id: create.end.id, ok: create.end.ok }
    },
    txnBegin: {
      trace: txnTrace,
      id: txn.begin.id,
      args: txn.begin.args ?? null,
      outcome: txn.end.outcome,
      txn: txn.end.txn,
      ingress: {
        route: txn.ingress.route,
        target: txn.ingress.target,
        status: txn.ingress.status,
        bytes: txn.ingress.bytes
      },
      begin: { id: txn.begin.id, decision: txn.begin.decision, tool: txn.begin.tool, transport: txn.begin.transport },
      end: { id: txn.end.id, ok: txn.end.ok, outcome: txn.end.outcome, txn: txn.end.txn }
    },
    resize: resizes,
    writes,
    openStreamReads
  };
}

/**
 * The hub leg's work-transaction assertions, read after the Files upload: the page's B2b
 * umbrella created one hidden pty (`terminal.create` with the fixed hidden goal), began one
 * persistent work transaction on it (`txn.begin`, purpose `the operator's page work on this
 * machine`), and every Required no-session call from that point — here the Files tab's
 * `files.list` and the upload's `files.write` — rides it as the top-level `txn` argument.
 *
 * The full event log is re-read here, so this also re-asserts the one-to-one shape over the pty
 * phase plus the work phase: every call begin has exactly one ingress row and one end (the one
 * allowance is an open `terminal.read` with a `terminal.stream` ingress); no duplicate ingress,
 * begin or end. The two session brackets are partitioned by `txn.begin` purpose; the only two
 * `terminal.create` calls are the operator's and the hidden work session's; the hidden create
 * must follow the operator session's own calls and precede the work txn.begin; and every
 * non-terminal Required call must follow the work txn.begin and carry its txn id as a top-level
 * `txn` argument, in the audit row and in the captured `/mcp` request alike.
 */
function checkWorkAudit({ hubId, listeners, rows, visible, visibleSessionId, work }) {
  const ingress = rows.filter((row) => row.kind === 'entry_route');
  const begins = rows.filter((row) => row.event === 'begin');
  const ends = rows.filter((row) => row.event === 'end');
  const ingressByTrace = new Map();
  for (const row of ingress) {
    assert(HEX32.test(row.trace ?? ''), `entry_route trace is not 32 hex: ${JSON.stringify(row.trace)}`);
    assert(!ingressByTrace.has(row.trace), `duplicate entry_route row for trace ${row.trace}`);
    ingressByTrace.set(row.trace, row);
  }
  // Target begin ids are per-namespace: the lifecycle `hub.designate` begin and the first call
  // begin both carry id 1 (only the call gets an end). Uniqueness is per call trace, not global;
  // every call trace must have exactly one begin and no duplicate end (pairFor/general loop).
  const callBeginCounts = new Map();
  for (const row of begins) {
    if (row.call === undefined) continue;
    assert(HEX32.test(row.call), `target begin call is not 32 hex: ${JSON.stringify(row.call)}`);
    callBeginCounts.set(row.call, (callBeginCounts.get(row.call) ?? 0) + 1);
  }
  for (const [trace, count] of callBeginCounts) {
    assertEqual(count, 1, `target begin row count for call trace ${trace}`);
  }
  const callTraceSet = new Set(begins.map((row) => row.call).filter(Boolean));
  for (const row of ingress) {
    if (row.route !== 'mcp.proxy') continue;
    assert(callTraceSet.has(row.trace), `mcp.proxy ingress trace ${row.trace} has no target begin pair`);
  }
  const pairFor = (trace) => {
    const matchingIngress = ingress.filter((row) => row.trace === trace);
    assertEqual(matchingIngress.length, 1, `entry_route ingress row count for trace ${trace}`);
    const matchingBegins = begins.filter((row) => row.call === trace);
    assertEqual(matchingBegins.length, 1, `target begin row count for trace ${trace}`);
    const begin = matchingBegins[0];
    const matchingEnds = ends.filter((row) => row.id === begin.id);
    assertEqual(matchingEnds.length, 1, `target end row count for id ${begin.id} (trace ${trace})`);
    return { ingress: matchingIngress[0], begin, end: matchingEnds[0] };
  };

  // ---- two session brackets, partitioned by the txn.begin purpose ----------------------------
  const txnBeginRows = begins.filter((row) => row.tool === 'txn.begin');
  assertEqual(txnBeginRows.length, 2, 'txn.begin begin row count (operator session + page work)');
  const operatorTxnRow = txnBeginRows.find((row) => /purpose=the operator's terminal session/.test(row.args ?? ''));
  const workTxnRow = txnBeginRows.find((row) => (row.args ?? '').includes(`purpose=${work.purpose}`));
  assert(operatorTxnRow, 'no txn.begin names the operator terminal session');
  assert(workTxnRow, `no txn.begin names the page work transaction (${work.purpose})`);
  assert(operatorTxnRow !== workTxnRow, 'the operator and page-work txn.begin are the same row');
  assertEqual(operatorTxnRow.call, visible.txnBegin.trace, 'operator txn.begin trace vs the pty-phase audit');

  const checkTxnPair = (pair, label) => {
    assertEqual(pair.ingress.route, 'mcp.proxy', `${label} txn.begin ingress route`);
    assertEqual(pair.ingress.target, hubId, `${label} txn.begin ingress target (hub self)`);
    assertEqual(pair.ingress.status, 200, `${label} txn.begin ingress status`);
    assert(Number.isInteger(pair.ingress.bytes) && pair.ingress.bytes > 0, `${label} txn.begin ingress bytes is not a positive integer`);
    assertEqual(pair.begin.decision, 'allow', `${label} txn.begin begin decision`);
    assertEqual(pair.begin.tool, 'txn.begin', `${label} txn.begin begin tool`);
    assertEqual(pair.begin.transport, 'mesh', `${label} txn.begin begin transport (hub self target)`);
    assertEqual(pair.end.ok, true, `${label} txn.begin end ok`);
    assertEqual(pair.end.id, pair.begin.id, `${label} txn.begin end id vs begin id`);
    assert(typeof pair.end.txn === 'string' && pair.end.txn.length > 0, `${label} txn.begin end does not name the started transaction`);
    assertEqual(pair.end.outcome, 'started', `${label} txn.begin end outcome`);
    return pair.end.txn;
  };
  const operatorTxnPair = pairFor(operatorTxnRow.call);
  const workTxnPair = pairFor(workTxnRow.call);
  const operatorTxnId = checkTxnPair(operatorTxnPair, 'operator');
  const workTxnId = checkTxnPair(workTxnPair, 'page-work');
  assertEqual(operatorTxnId, visible.txnBegin.txn, 'operator txn.begin end txn vs the pty-phase audit');
  assert(workTxnId !== operatorTxnId, `the page work transaction reuses the operator session txn id ${workTxnId}`);

  const txnCalls = listeners.mcpCalls.filter((call) => call.tool === 'txn.begin');
  assertEqual(txnCalls.length, 2, 'captured /mcp txn.begin requests');
  const operatorTxnCall = txnCalls.find((call) => call.args.purpose === "the operator's terminal session");
  const workTxnCall = txnCalls.find((call) => call.args.purpose === work.purpose);
  assert(operatorTxnCall, 'captured txn.begin request args omit the operator session purpose');
  assert(workTxnCall, `captured txn.begin request args omit the page work purpose (${work.purpose})`);
  assertEqual(operatorTxnCall.args.session, visibleSessionId, 'operator txn.begin request session');
  assertEqual(operatorTxnCall.response?.bytes, operatorTxnPair.ingress.bytes, 'operator txn.begin captured response bytes vs ingress bytes');
  assertEqual(operatorTxnCall.answer?.txn, operatorTxnId, 'operator txn.begin answer txn vs end txn');
  assert(workTxnCall.args.session, 'captured page-work txn.begin request did not name the hidden session');
  assertEqual(workTxnCall.response?.bytes, workTxnPair.ingress.bytes, 'page-work txn.begin captured response bytes vs ingress bytes');
  assertEqual(workTxnCall.answer?.txn, workTxnId, 'page-work txn.begin answer txn vs end txn');

  // ---- the only two terminal.create calls: operator session + hidden work session ------------
  const createRows = begins.filter((row) => row.tool === 'terminal.create');
  assertEqual(createRows.length, 2, 'terminal.create begin row count (operator session + hidden work session)');
  const operatorCreateRow = createRows.find((row) => row.call === visible.create.trace);
  assert(operatorCreateRow, 'the pty-phase terminal.create is missing from the full audit log');
  const hiddenCreateRow = createRows.find((row) => row !== operatorCreateRow);
  const operatorCreatePair = pairFor(operatorCreateRow.call);
  const hiddenCreatePair = pairFor(hiddenCreateRow.call);
  const checkCreatePair = (pair, label) => {
    assertEqual(pair.ingress.route, 'mcp.proxy', `${label} terminal.create ingress route`);
    assertEqual(pair.ingress.target, hubId, `${label} terminal.create ingress target (hub self)`);
    assertEqual(pair.ingress.status, 200, `${label} terminal.create ingress status`);
    assert(Number.isInteger(pair.ingress.bytes) && pair.ingress.bytes > 0, `${label} terminal.create ingress bytes is not a positive integer`);
    assertEqual(pair.begin.decision, 'allow', `${label} terminal.create begin decision`);
    assertEqual(pair.begin.tool, 'terminal.create', `${label} terminal.create begin tool`);
    assertEqual(pair.begin.transport, 'mesh', `${label} terminal.create begin transport (hub self target)`);
    assertEqual(pair.begin.bootstrap, true, `${label} terminal.create begin bootstrap`);
    assertEqual(pair.end.ok, true, `${label} terminal.create end ok`);
    assertEqual(pair.end.id, pair.begin.id, `${label} terminal.create end id vs begin id`);
  };
  checkCreatePair(operatorCreatePair, 'operator');
  checkCreatePair(hiddenCreatePair, 'hidden');
  const createCalls = listeners.mcpCalls.filter((call) => call.tool === 'terminal.create');
  assertEqual(createCalls.length, 2, 'captured /mcp terminal.create requests');
  const operatorCreateCall = createCalls.find((call) => call.args.goal === null);
  const hiddenCreateCall = createCalls.find((call) => call.args.goal === work.goal);
  assert(operatorCreateCall, 'the operator session terminal.create request unexpectedly carried a session goal');
  assert(hiddenCreateCall, `no captured terminal.create request carried the hidden work-session goal (${work.goal})`);
  assertEqual(operatorCreateCall.args.kind, 'pty', 'operator terminal.create request kind');
  assertEqual(hiddenCreateCall.args.kind, 'pty', 'hidden terminal.create request kind');
  assertEqual(hiddenCreateCall.args.session, null, 'hidden terminal.create request names a pre-existing session');
  assertEqual(operatorCreateCall.response?.bytes, operatorCreatePair.ingress.bytes, 'operator terminal.create captured response bytes vs ingress bytes');
  assertEqual(hiddenCreateCall.response?.bytes, hiddenCreatePair.ingress.bytes, 'hidden terminal.create captured response bytes vs ingress bytes');
  assert(hiddenCreateCall.answer?.id, `the hidden terminal.create answer did not name its session: ${JSON.stringify(hiddenCreateCall.answer ?? null)}`);
  assertEqual(hiddenCreateCall.answer?.kind, 'pty', 'hidden terminal.create answer kind');
  const hiddenSessionId = hiddenCreateCall.answer.id;
  assertEqual(workTxnCall.args.session, hiddenSessionId, 'hidden terminal.create answer id vs page-work txn.begin request session');
  assert(hiddenSessionId !== visibleSessionId, `hidden work session id ${hiddenSessionId} equals the operator session id`);
  // The device does not currently record terminal.create args in its target begin row (the
  // operator create's args are absent too), so the goal is proven request-side (the captured
  // `/mcp` request body) and device-side (the hidden row's goal in the raw `terminal.list` answer
  // below). If a future device records create args, they must carry that goal, not something else.
  if (hiddenCreateRow.args !== undefined && hiddenCreateRow.args !== null) {
    assert(
      String(hiddenCreateRow.args).includes(work.goal),
      `hidden terminal.create audit args do not carry the hidden-session goal: ${JSON.stringify(hiddenCreateRow.args)}`
    );
  }

  // The raw terminal.list answer(s) the device gave after the hidden session existed: the device
  // lists it (and carries its goal); the page's filter, not the device, keeps it out of the UI.
  const terminalListCalls = listeners.mcpCalls.filter((call) => call.tool === 'terminal.list');
  const listingHidden = terminalListCalls.filter((call) => call.answer?.ids?.includes(hiddenSessionId));
  assert(
    listingHidden.length >= 1,
    'the device never listed the hidden work session in a captured terminal.list answer (the page filter was not exercised)'
  );
  assert(
    listingHidden.some((call) => (call.answer.goals ?? []).includes(work.goal)),
    'the raw terminal.list answer naming the hidden work session did not carry its goal'
  );

  // ---- order: operator bracket -> hidden create -> work txn.begin -> Required calls -----------
  const lastOperatorBegin = Math.max(
    visible.create.begin.id,
    visible.txnBegin.id,
    ...visible.resize.map((row) => row.begin.id),
    ...visible.writes.map((row) => row.begin.id)
  );
  assert(
    hiddenCreatePair.begin.id > lastOperatorBegin,
    `the hidden work session was created (id ${hiddenCreatePair.begin.id}) before the operator session's calls finished (last id ${lastOperatorBegin})`
  );
  assert(
    hiddenCreatePair.begin.id < workTxnPair.begin.id,
    `the page work txn.begin (id ${workTxnPair.begin.id}) preceded the hidden terminal.create (id ${hiddenCreatePair.begin.id})`
  );

  // ---- every call one-to-one: ingress + begin + one end (open stream read the one allowance) -
  const openStreamReads = [];
  const streamReads = [];
  const beginsByTool = {};
  for (const begin of begins) {
    beginsByTool[begin.tool] = (beginsByTool[begin.tool] ?? 0) + 1;
    if (!begin.call) continue;
    assert(
      ingressByTrace.has(begin.call),
      `call begin id ${begin.id} (${begin.tool}, trace ${begin.call}) has no entry_route ingress row`
    );
    const matchingEnds = ends.filter((row) => row.id === begin.id);
    assert(matchingEnds.length <= 1, `duplicate target end rows for call id ${begin.id} (${matchingEnds.length})`);
    if (begin.tool === 'terminal.read') {
      assert(
        String(begin.args ?? '').includes(visibleSessionId),
        `terminal.read args do not name the operator session ${visibleSessionId}: ${JSON.stringify(begin.args)}`
      );
      assert(
        !String(begin.args ?? '').includes(hiddenSessionId),
        `terminal.read args name the hidden work session ${hiddenSessionId}: ${JSON.stringify(begin.args)}`
      );
      const streamRows = ingress.filter((row) => row.route === 'terminal.stream' && row.trace === begin.call);
      assertEqual(streamRows.length, 1, `terminal.read ingress row count (trace ${begin.call})`);
      const streamRow = streamRows[0];
      assertEqual(streamRow.target, hubId, `terminal.read ingress target (trace ${begin.call})`);
      assertEqual(streamRow.status, 200, `terminal.read ingress status (trace ${begin.call})`);
      assert(
        Number.isInteger(streamRow.bytes) && streamRow.bytes >= 0,
        `terminal.read ingress bytes is not a non-negative integer (trace ${begin.call})`
      );
      if (matchingEnds.length === 1) {
        const end = matchingEnds[0];
        // A read that the page detached (leaving the Terminal tab for Files) ends `ok:false` on its
        // own stream close; that is a teardown, not a refused call. Record it as it is.
        assertEqual(typeof end.ok, 'boolean', `terminal.read end ok is not a boolean (trace ${begin.call})`);
        streamReads.push({
          id: begin.id,
          trace: begin.call,
          ended: true,
          ingress: { route: streamRow.route, target: streamRow.target, status: streamRow.status, bytes: streamRow.bytes },
          end: { id: end.id, ok: end.ok, outcome: end.outcome ?? null }
        });
      } else {
        openStreamReads.push({
          id: begin.id,
          trace: begin.call,
          tool: begin.tool,
          args: begin.args ?? null,
          ingress: { route: streamRow.route, target: streamRow.target, status: streamRow.status, bytes: streamRow.bytes },
          end: 'open while the page terminal.stream is attached; the end row arrives when the stream closes'
        });
        streamReads.push({
          id: begin.id,
          trace: begin.call,
          ended: false,
          ingress: { route: streamRow.route, target: streamRow.target, status: streamRow.status, bytes: streamRow.bytes },
          end: 'open at audit read'
        });
      }
      continue;
    }
    if (matchingEnds.length === 0) {
      throw new Error(
        `target begin id ${begin.id} (${begin.tool}, trace ${begin.call}) has no end row and is not a terminal.read`
      );
    }
    const ingressRow = ingressByTrace.get(begin.call);
    assertEqual(ingressRow.route, 'mcp.proxy', `${begin.tool} ingress route (trace ${begin.call})`);
  }
  if (openStreamReads.length > 1) {
    throw new Error(`more than one open terminal.stream read at audit read: ${openStreamReads.map((row) => row.trace).join(', ')}`);
  }
  // The hidden work session is a pty, but nothing attaches to it: no terminal.read/write/resize/
  // close/screen call may name it (the page only lists/creates it and begins its transaction).
  const terminalOpRows = begins.filter((row) =>
    ['terminal.read', 'terminal.write', 'terminal.resize', 'terminal.close', 'terminal.screen'].includes(row.tool)
  );
  for (const row of terminalOpRows) {
    assert(
      !String(row.args ?? '').includes(hiddenSessionId),
      `${row.tool} names the hidden work session ${hiddenSessionId}: ${JSON.stringify(row.args)}`
    );
  }
  assertEqual(
    terminalOpRows.filter((row) => row.tool === 'terminal.close').length,
    0,
    'a terminal.close was observed before the audit read (the pagehide cleanup runs at browser close, after this read)'
  );

  // ---- Required non-terminal calls ride the work txn (top-level `txn`), in audit + request ----
  const requiredSet = new Set(work.requiredTools);
  const requiredRows = begins
    .filter((row) => requiredSet.has(row.tool))
    .sort((left, right) => left.id - right.id);
  assert(
    requiredRows.length >= 2,
    `the page work transaction carried ${requiredRows.length} Required non-terminal call(s) (expected at least files.list + files.write)`
  );
  assert(
    requiredRows.some((row) => row.tool === 'files.write'),
    'no files.write call rode the page work transaction'
  );
  assert(
    requiredRows.some((row) => row.tool === 'files.list'),
    'no files.list call rode the page work transaction'
  );
  const nonTerminal = requiredRows.map((begin) => {
    const trace = begin.call;
    assert(HEX32.test(trace), 'Required non-terminal begin has no 32-hex trace');
    const pair = pairFor(trace);
    assertEqual(pair.ingress.route, 'mcp.proxy', `${begin.tool} ingress route`);
    assertEqual(pair.ingress.target, hubId, `${begin.tool} ingress target (hub self)`);
    assertEqual(pair.ingress.status, 200, `${begin.tool} ingress status`);
    assert(Number.isInteger(pair.ingress.bytes) && pair.ingress.bytes > 0, `${begin.tool} ingress bytes is not a positive integer`);
    assertEqual(pair.begin.decision, 'allow', `${begin.tool} begin decision`);
    assertEqual(pair.begin.transport, 'mesh', `${begin.tool} begin transport (hub self target)`);
    assertEqual(pair.begin.txn, workTxnId, `${begin.tool} begin must carry the page work txn id (trace ${trace})`);
    assert(
      workTxnPair.begin.id < pair.begin.id,
      `${begin.tool} (id ${pair.begin.id}) must follow the page work txn.begin (id ${workTxnPair.begin.id})`
    );
    assertEqual(pair.end.ok, true, `${begin.tool} end ok (trace ${trace})`);
    return {
      tool: begin.tool,
      trace,
      txn: pair.begin.txn ?? null,
      args: begin.args ?? null,
      ingress: { route: pair.ingress.route, target: pair.ingress.target, status: pair.ingress.status, bytes: pair.ingress.bytes },
      begin: {
        id: pair.begin.id,
        decision: pair.begin.decision,
        tool: pair.begin.tool,
        transport: pair.begin.transport,
        txn: pair.begin.txn ?? null
      },
      end: { id: pair.end.id, ok: pair.end.ok, txn: pair.end.txn ?? null }
    };
  });
  const capturedByTool = (tool) => listeners.mcpCalls.filter((call) => call.tool === tool);
  for (const tool of ['files.list', 'files.write']) {
    const calls = capturedByTool(tool);
    const rowsForTool = nonTerminal.filter((row) => row.tool === tool);
    assertEqual(calls.length, rowsForTool.length, `captured /mcp ${tool} count vs audit begin count`);
    for (let index = 0; index < rowsForTool.length; index += 1) {
      const call = calls[index];
      const row = rowsForTool[index];
      assertEqual(call.args.txn, workTxnId, `${tool} captured /mcp request txn argument (index ${index})`);
      assertEqual(call.response?.bytes, row.ingress.bytes, `${tool} captured /mcp response bytes vs ingress bytes (index ${index})`);
    }
  }
  const writeRowForArgs = nonTerminal.find((row) => row.tool === 'files.write');
  assert(
    (writeRowForArgs.args ?? '').includes(work.uploadName),
    `the files.write audit begin args do not name the upload: ${JSON.stringify(writeRowForArgs.args)}`
  );
  const writeCalls = capturedByTool('files.write');
  assertEqual(writeCalls.length, 1, 'captured files.write upload count');
  assertEqual(writeCalls[0].args.path, work.uploadName, 'files.write request path');
  assertEqual(writeCalls[0].args.encoding, 'base64', 'files.write request encoding');
  const listCalls = capturedByTool('files.list');
  assert(
    listCalls.length >= 2,
    `expected at least 2 files.list calls (Files tab mount + post-upload refresh), captured ${listCalls.length}`
  );
  const firstNonTerminal = Math.min(...nonTerminal.map((row) => row.begin.id));
  assert(
    workTxnPair.begin.id < firstNonTerminal,
    `the first Required non-terminal call (id ${firstNonTerminal}) preceded the page work txn.begin (id ${workTxnPair.begin.id})`
  );

  const order = {
    operatorCreate: visible.create.begin.id,
    operatorTxnBegin: visible.txnBegin.id,
    lastOperatorBegin,
    hiddenCreate: hiddenCreatePair.begin.id,
    workTxnBegin: workTxnPair.begin.id,
    firstNonTerminal,
    lastNonTerminal: Math.max(...nonTerminal.map((row) => row.begin.id)),
    filesList: nonTerminal.filter((row) => row.tool === 'files.list').map((row) => row.begin.id),
    filesWrite: nonTerminal.filter((row) => row.tool === 'files.write').map((row) => row.begin.id)
  };

  return {
    ingressRows: ingress.length,
    beginRows: begins.length,
    endRows: ends.length,
    beginsByTool,
    traceShared: true,
    duplicateRows: 0,
    creates: {
      operator: {
        trace: operatorCreateRow.call,
        id: operatorCreatePair.begin.id,
        request: { kind: operatorCreateCall.args.kind, goal: operatorCreateCall.args.goal, session: operatorCreateCall.args.session },
        sessionId: visibleSessionId
      },
      hidden: {
        trace: hiddenCreateRow.call,
        id: hiddenCreatePair.begin.id,
        args: hiddenCreateRow.args ?? null,
        requestRole: 'hidden work session',
        request: { kind: hiddenCreateCall.args.kind, goal: hiddenCreateCall.args.goal, session: hiddenCreateCall.args.session },
        answerId: hiddenSessionId,
        ingress: {
          route: hiddenCreatePair.ingress.route,
          target: hiddenCreatePair.ingress.target,
          status: hiddenCreatePair.ingress.status,
          bytes: hiddenCreatePair.ingress.bytes
        },
        begin: {
          id: hiddenCreatePair.begin.id,
          decision: hiddenCreatePair.begin.decision,
          tool: hiddenCreatePair.begin.tool,
          transport: hiddenCreatePair.begin.transport,
          bootstrap: hiddenCreatePair.begin.bootstrap ?? null
        },
        end: { id: hiddenCreatePair.end.id, ok: hiddenCreatePair.end.ok }
      }
    },
    txnBegins: {
      operator: {
        trace: operatorTxnRow.call,
        id: operatorTxnPair.begin.id,
        args: operatorTxnRow.args ?? null,
        outcome: operatorTxnPair.end.outcome,
        txn: operatorTxnId,
        session: operatorTxnCall.args.session,
        ingress: {
          route: operatorTxnPair.ingress.route,
          target: operatorTxnPair.ingress.target,
          status: operatorTxnPair.ingress.status,
          bytes: operatorTxnPair.ingress.bytes
        },
        begin: {
          id: operatorTxnPair.begin.id,
          decision: operatorTxnPair.begin.decision,
          tool: operatorTxnPair.begin.tool,
          transport: operatorTxnPair.begin.transport
        },
        end: { id: operatorTxnPair.end.id, ok: operatorTxnPair.end.ok, outcome: operatorTxnPair.end.outcome, txn: operatorTxnPair.end.txn }
      },
      work: {
        trace: workTxnRow.call,
        id: workTxnPair.begin.id,
        args: workTxnRow.args ?? null,
        purpose: work.purpose,
        session: workTxnCall.args.session,
        outcome: workTxnPair.end.outcome,
        txn: workTxnId,
        ingress: {
          route: workTxnPair.ingress.route,
          target: workTxnPair.ingress.target,
          status: workTxnPair.ingress.status,
          bytes: workTxnPair.ingress.bytes
        },
        begin: {
          id: workTxnPair.begin.id,
          decision: workTxnPair.begin.decision,
          tool: workTxnPair.begin.tool,
          transport: workTxnPair.begin.transport
        },
        end: { id: workTxnPair.end.id, ok: workTxnPair.end.ok, outcome: workTxnPair.end.outcome, txn: workTxnPair.end.txn }
      }
    },
    work: { sessionId: hiddenSessionId, txnId: workTxnId, sessionGoal: work.goal, purpose: work.purpose },
    nonTerminal,
    streamReads,
    openStreamReads,
    ptyPhaseOpenReads: visible.openStreamReads.map((row) => {
      const final = streamReads.find((entry) => entry.trace === row.trace);
      return {
        id: row.id,
        trace: row.trace,
        state: final?.ended ? `ended after the page left the Terminal tab (ok=${String(final.end.ok)})` : 'still open at audit read'
      };
    }),
    order,
    rawTerminalList: {
      calls: terminalListCalls.length,
      callsNamingHidden: listingHidden.length,
      goalsCarried: listingHidden.flatMap((call) => call.answer.goals ?? []).filter((goal) => goal === work.goal).length,
      listedByDevice: true
    }
  };
}

// ---------- local leg -----------------------------------------------------------------------

async function runLocalLeg() {
  const state = { leg: 'local', phase: 'setup', dirs: null, pid: null };
  const root = path.join(OUT, 'run-local');
  const dirs = {
    root,
    data: path.join(root, 'data'),
    install: path.join(root, 'install'),
    logs: path.join(root, 'logs')
  };
  state.dirs = dirs;
  mkdirSync(dirs.logs, { recursive: true });
  let child = null;
  let browser = null;
  let page = null;
  const evidence = {
    leg: 'local',
    releaseVersion: RELEASE_VERSION,
    fixtureRoot: KEEP ? root : null
  };

  try {
    state.phase = 'local:start';
    const [port] = await freePorts(1);
    const args = [
      '--install', dirs.install,
      '--data', dirs.data,
      '--port', String(port),
      '--release-version', RELEASE_VERSION
    ];
    state.args = args;
    child = startChild(BIN, args, path.join(dirs.logs, 'local.log'));
    state.pid = child.pid;
    const base = `http://127.0.0.1:${port}`;
    const origin = `http://127.0.0.1:${port}`;

    state.phase = 'local:health';
    const health = await waitForHealth(base, { timeoutMs: wait(20_000), child, label: 'local /health' });
    assertEqual(health.status, 'ok', 'local /health status');
    assertEqual(health.version, RELEASE_VERSION, 'local /health version');
    assertEqual(health.scope, 'local', 'local /health scope');
    assertEqual(health.role, 'node', 'local /health role');
    assertEqual(health.devices, 0, 'local /health devices');
    evidence.health = health;

    state.phase = 'local:session';
    const session = await httpGet(`${base}/session`);
    assertEqual(session.status, 200, 'local /session status');
    const sessionDoc = session.json();
    assertEqual(sessionDoc.authenticated, true, 'local /session authenticated');
    assertEqual(sessionDoc.via, 'local', 'local /session via');
    assertEqual(sessionDoc.scope, 'local', 'local /session scope');
    assert(HEX64.test(sessionDoc.device_id ?? ''), 'local /session device_id is not 64 hex');
    assert(!('hub_origin' in sessionDoc), 'a plain local boot recorded a hub_origin');
    evidence.session = {
      authenticated: true,
      via: sessionDoc.via,
      scope: sessionDoc.scope,
      deviceId: sessionDoc.device_id,
      email: sessionDoc.email ?? null,
      hubOrigin: null
    };
    const selfDevice = sessionDoc.device_id;

    state.phase = 'local:identity';
    const nonce = randomBytes(16).toString('hex');
    const identity = await httpGet(`${base}/entry/identity?nonce=${nonce}`);
    assertEqual(identity.status, 404, 'local /entry/identity status');
    assertEqual(identity.text, '{"error":"not_found"}', 'local /entry/identity body');
    evidence.entryIdentity = { status: 404, body: 'not_found', nonce: 'not echoed' };

    state.phase = 'local:page';
    const rootPage = await httpGet(`${base}/`);
    evidence.page = assertStampedPage(rootPage, 'local GET /');
    assertEqual(evidence.page.metaVersion, health.version, 'local page meta console-version vs /health.version');
    const appPage = await httpGet(`${base}/app`);
    assertEqual(appPage.status, 200, 'local GET /app status');
    assertEqual(appPage.text, rootPage.text, 'local /app body vs / body');
    evidence.app = { status: appPage.status, sameAsRoot: true };

    state.phase = 'local:journal';
    const journal = await httpGet(`${base}/journal/read`);
    assertEqual(journal.status, 200, 'local /journal/read status');
    const journalDoc = journal.json();
    assertEqual(journalDoc.journal, true, 'local /journal/read journal flag');
    assert(Array.isArray(journalDoc.rows) && journalDoc.rows.length >= 1, 'local /journal/read has no rows');
    assert(Number.isInteger(journalDoc.last_seq) && journalDoc.last_seq >= 1, 'local /journal/read last_seq');
    assert(
      journalDoc.rows.every((row) => typeof row.seq === 'number' && typeof row.type === 'string'),
      'local /journal/read row shape is not the device journal summary'
    );
    const foreign = 'f'.repeat(64);
    const journalForeign = await httpGet(`${base}/journal/read?device=${foreign}`);
    assertEqual(journalForeign.status, 200, 'local /journal/read?device=<other> status');
    assertEqual(journalForeign.text, journal.text, 'local /journal/read?device=<other> answered a different window (cross-device read)');
    evidence.journal = {
      status: 200,
      rows: journalDoc.rows.length,
      lastSeq: journalDoc.last_seq,
      oldestSeq: journalDoc.oldest_seq ?? null,
      deviceQueryIgnored: true,
      rowTypes: journalDoc.rows.map((row) => row.type).slice(0, 8)
    };

    state.phase = 'local:events';
    const sse = await readSse(`${base}/events`, wait(10_000));
    assertEqual(sse.status, 200, 'local /events status');
    assert(/text\/event-stream/i.test(sse.headers['content-type'] ?? ''), `local /events content-type is ${sse.headers['content-type']}`);
    assert(/^event: snapshot$/m.test(sse.text) || /event: snapshot/.test(sse.text), 'local /events did not open with a snapshot');
    assert(!/event: activity/.test(sse.text), 'local /events carried a console activity event');
    const deviceIds = [...sse.text.matchAll(/"device":"([0-9a-f]{64})"/g)].map((match) => match[1]);
    assert(
      deviceIds.every((id) => id === selfDevice),
      `local /events carried another device: ${[...new Set(deviceIds)].join(', ')}`
    );
    evidence.events = {
      status: 200,
      contentType: sse.headers['content-type'],
      snapshot: true,
      deviceIds: [...new Set(deviceIds)],
      onlySelf: true
    };

    state.phase = 'local:mcp-unauthorized';
    const mcpGet = await httpGet(`${base}/mcp`);
    assertEqual(mcpGet.status, 401, 'local GET /mcp status');
    assertEqual(mcpGet.json().error, 'unauthorized', 'local GET /mcp error');
    try {
      const response = await fetch(`${base}/mcp`, {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: '{}',
        signal: AbortSignal.timeout(wait(10_000))
      });
      const text = await response.text();
      assertEqual(response.status, 401, 'local POST /mcp without token status');
      assertEqual(JSON.parse(text).error, 'unauthorized', 'local POST /mcp without token error');
    } catch (error) {
      if (error.message?.includes('expected')) throw error;
      throw new Error(`local POST /mcp without token failed: ${error.message}`);
    }
    evidence.mcp = { get: 401, postWithoutToken: 401, forwarder: false };

    state.phase = 'local:closed-routes';
    const closedRoutes = [
      '/fleet',
      `/fleet/${foreign}`,
      `/fleet/${selfDevice}/connections`,
      '/tokens',
      '/grants',
      '/members',
      '/workspace',
      '/workspace/policy',
      '/enroll',
      '/enroll/status',
      '/devices',
      '/principal/assertion',
      '/auth',
      '/next',
      '/audit',
      '/audit/day',
      '/audit/source',
      '/audit/export',
      '/audit/join',
      '/journal/day',
      '/mesh',
      '/tools',
      '/installer',
      '/installer/download',
      '/mcp/all',
      `/mcp/${foreign}`,
      `/terminal/${foreign}/session-1/stream`,
      '/api/panel/bootstrap',
      '/api/panel/bootstrap/redeem'
    ];
    const closedResults = [];
    for (const route of closedRoutes) {
      const response = await httpGet(`${base}${route}`);
      assertEqual(response.status, 404, `local GET ${route} status`);
      assertEqual(response.text, '{"error":"not_found"}', `local GET ${route} body`);
      closedResults.push({ method: 'GET', path: route, status: 404, error: 'not_found' });
    }
    for (const [method, route] of [
      ['POST', '/fleet'],
      ['POST', '/grants'],
      ['POST', '/tokens'],
      ['POST', '/auth'],
      ['POST', '/workspace/policy'],
      ['POST', '/mcp/all']
    ]) {
      const response = await fetch(`${base}${route}`, {
        method,
        headers: { 'content-type': 'application/json' },
        body: '{}',
        signal: AbortSignal.timeout(wait(10_000))
      });
      const text = await response.text();
      assertEqual(response.status, 404, `local ${method} ${route} status`);
      assertEqual(text, '{"error":"not_found"}', `local ${method} ${route} body`);
      closedResults.push({ method, path: route, status: 404, error: 'not_found' });
    }
    evidence.closedRoutes = { count: closedResults.length, routes: closedResults };

    // --- browser leg -----------------------------------------------------------------------
    state.phase = 'local:browser';
    browser = await chromium.launch({
      executablePath: CHROMIUM,
      headless: true,
      args: ['--no-sandbox']
    });
    const context = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      locale: 'en-US'
    });
    page = await context.newPage();
    page.setDefaultTimeout(wait(30_000));
    page.setDefaultNavigationTimeout(wait(30_000));
    const listeners = attachPageListeners(page, origin, state);

    state.phase = 'local:page-boot';
    await page.goto(`${base}/`, { waitUntil: 'domcontentloaded', timeout: wait(30_000) });
    const firstVisit = await waitForApp(page, { timeoutMs: wait(30_000), side: 'local' });
    assert(!firstVisit.noticeShown, 'the local page showed an entry first-visit notice');
    const localSession = await inPageJson(page, '/session');
    assertEqual(localSession.status, 200, 'in-page local /session status');
    assertEqual(localSession.body.scope, 'local', 'in-page local /session scope');
    assertEqual(localSession.body.via, 'local', 'in-page local /session via');
    evidence.browser = {
      url: page.url(),
      sessionScope: localSession.body.scope,
      sessionVia: localSession.body.via,
      deviceId: localSession.body.device_id
    };

    // The page renders the real shell: heading, rail, and no Access destination at 1280.
    const railLabels = await page
      .locator('.rail [data-destination]')
      .evaluateAll((elements) =>
        elements.filter((element) => element.getClientRects().length > 0).map((element) => ({
          destination: element.getAttribute('data-destination'),
          label: (element.textContent || '').trim()
        }))
      );
    assertEqual(
      railLabels.map((entry) => entry.destination).join(','),
      'home,machines,activity,device',
      'local rail destinations at 1280 (Access must be hidden)'
    );
    assert(
      !railLabels.some((entry) => entry.destination === 'access'),
      'the local rail carries an Access destination'
    );
    assertEqual(
      railLabels.map((entry) => entry.label).join(','),
      'Overview,Machines,Activity,Device',
      'local rail labels at 1280'
    );
    assertEqual(
      await page.locator('[data-destination="access"]').count(),
      0,
      'the local page DOM holds an [data-destination="access"] at 1280'
    );
    await page.screenshot({ path: path.join(OUT, 'local-home.png') }).catch(() => {});
    const localPin = await page.evaluate((prefix) =>
      Object.keys(localStorage).some((key) => key.startsWith(prefix)), PIN_KEY_PREFIX);
    assert(!localPin, 'the local page pinned an entry identity (there is no /entry/identity locally)');

    // Direct #access draws the hub-only copy and no Access controls.
    state.phase = 'local:access';
    await page.evaluate(() => {
      window.location.hash = '#access';
    });
    await page.getByRole('heading', { name: 'Access is on the hub', exact: true, level: 1 }).waitFor({
      timeout: wait(10_000)
    });
    const accessCopy = await page.locator('.access-hub-only').innerText();
    const accessDescription =
      "Tokens, workspace trust and grants are managed at the hub's Access page; this local entry serves only this device.";
    const accessHint =
      'This device is in local scope. Tokens, workspace policy and device grants are managed at the hub origin.';
    assert(accessCopy.includes('Access is on the hub'), 'the hub-only heading is missing from the Access copy');
    assert(accessCopy.includes(accessDescription), `the hub-only description is not the exact page text: ${JSON.stringify(accessCopy.slice(0, 240))}`);
    assert(accessCopy.includes(accessHint), 'the hub-only hint is not the exact page text');
    assertEqual(await page.locator('.access-page').count(), 0, 'AccessPage is mounted on local scope');
    assertEqual(await page.locator('.access-hub-only a').count(), 0, 'the hub-only copy draws a hub link without a recorded hub_origin');
    const accessMainText = await page.locator('main').innerText().catch(() => '');
    assert(/Tokens, workspace trust and grants are managed at the hub's Access page/.test(accessMainText), 'the local #access main text lost the hub-only sentence');
    assert(!/Connect a client|Create token|Invite|Save policy/i.test(accessMainText), 'the local #access main draws an Access control');
    await page.screenshot({ path: path.join(OUT, 'local-access.png') }).catch(() => {});
    evidence.access = {
      heading: 'Access is on the hub',
      description: accessDescription,
      hint: accessHint,
      hubLink: null,
      accessPageMounted: false
    };

    // Phone width: the bottom bar carries the same four, no Access.
    state.phase = 'local:rail-390';
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(wait(300));
    const phoneLabels = await page
      .locator('.mobile-tabbar [data-destination]')
      .evaluateAll((elements) =>
        elements.filter((element) => element.getClientRects().length > 0).map((element) => ({
          destination: element.getAttribute('data-destination'),
          label: (element.textContent || '').trim()
        }))
      );
    assertEqual(
      phoneLabels.map((entry) => entry.destination).join(','),
      'home,machines,activity,device',
      'local phone bar destinations at 390 (Access must be hidden)'
    );
    assertEqual(
      phoneLabels.map((entry) => entry.label).join(','),
      'Overview,Machines,Activity,Device',
      'local phone bar labels at 390'
    );
    assertEqual(
      await page.locator('[data-destination="access"]').count(),
      0,
      'the local page DOM holds an [data-destination="access"] at 390'
    );
    await page.screenshot({ path: path.join(OUT, 'local-390.png') }).catch(() => {});
    evidence.rail = {
      at1280: railLabels.map((entry) => `${entry.destination}:${entry.label}`),
      at390: phoneLabels.map((entry) => `${entry.destination}:${entry.label}`),
      accessDestination: false
    };

    // Network: no hub-only read may be asked. The page's known boot probes that 404 on a local
    // entry (bootstrap, identity, installer) are expected refusals; `/audit*` is hub-only and must
    // not be called at all, even though the entry would answer 404.
    state.phase = 'local:network';
    // The Lead's 2026-12-16 ruling: the local page's pre-existing *closed* reads
    // (`/api/panel/bootstrap`, `/entry/identity?nonce=`, `/installer`, `/audit/day`,
    // `/audit/source`) are observed page behaviour that answers 404 `not_found`; they are recorded
    // as a hygiene follow-up (C5e/page cleanup), not failures. Every hub/control/forward read is
    // still forbidden outright: zero requests to these paths.
    const forbiddenPatterns = [
      { pattern: /^\/fleet(\/|$)/, name: '/fleet' },
      { pattern: /^\/tokens(\/|$)/, name: '/tokens' },
      { pattern: /^\/grants(\/|$)/, name: '/grants' },
      { pattern: /^\/workspace(\/|$)/, name: '/workspace' },
      { pattern: /^\/enroll(\/|$)/, name: '/enroll' },
      { pattern: /^\/members(\/|$)/, name: '/members' },
      { pattern: /^\/mcp(\/|$)/, name: '/mcp*' },
      { pattern: /^\/principal\//, name: '/principal/*' },
      { pattern: /^\/devices(\/|$)/, name: '/devices*' },
      { pattern: /^\/journal\/day$/, name: '/journal/day' },
      { pattern: /^\/terminal\//, name: '/terminal/*' },
      { pattern: /^\/audit\/join$/, name: '/audit/join' },
      { pattern: /^\/audit\/export$/, name: '/audit/export' },
      { pattern: /^\/audit$/, name: '/audit (window)' }
    ];
    const forbiddenRequests = [];
    for (const request of listeners.requests) {
      for (const rule of forbiddenPatterns) {
        if (rule.pattern.test(request.path)) {
          forbiddenRequests.push({ method: request.method, path: request.path + (request.search ?? ''), rule: rule.name });
          break;
        }
      }
    }
    assert(
      forbiddenRequests.length === 0,
      `the local-scope page requested hub-only path(s): ${forbiddenRequests
        .map((entry) => `${entry.method} ${entry.path} (${entry.rule})`)
        .join('; ')}`
    );
    const localAllowedBad = expectedBadFor('local');
    const unexpectedBad = listeners.badResponses.filter(
      (entry) => !localAllowedBad.some((ok) => ok.path === entry.path && ok.status === entry.status)
    );
    assert(
      unexpectedBad.length === 0,
      `unexpected HTTP refusal(s) on the local page: ${unexpectedBad
        .map((entry) => `${entry.status} ${entry.method} ${entry.path}${entry.search}`)
        .join('; ')}`
    );
    const closedProbePaths = ['/api/panel/bootstrap', '/entry/identity', '/installer', '/audit/day', '/audit/source'];
    const closedProbes = (listeners.badBodies || []).filter((entry) => closedProbePaths.includes(entry.path));
    assert(
      closedProbes.length >= 3,
      `the local page's known closed probes were not observed (${closedProbes.map((entry) => entry.path).join(', ') || 'none'})`
    );
    for (const probe of closedProbes) {
      assertEqual(probe.status, 404, `local closed probe ${probe.path} status`);
      assertEqual(probe.body, '{"error":"not_found"}', `local closed probe ${probe.path} body`);
    }
    // No closed read answers anything but `not_found`, and none of them is retry-spun.
    const counts = new Map();
    for (const request of listeners.requests) {
      const key = `${request.method} ${request.path}`;
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    const retried = [...counts].filter(([key, count]) => count > 3 && !key.startsWith('GET /events'));
    assert(retried.length === 0, `the local page retry-spun request(s): ${retried.map(([key, count]) => `${key} x${count}`).join(', ')}`);

    // No hub data reached the page: the hub-only views are not mounted and the page holds none of
    // the fleet/token/Access controls whose reads were forbidden.
    const hubData = {
      machineCards: await page.locator('.machine-work-card').count(),
      accessPages: await page.locator('.access-page').count(),
      tokenRows: await page.locator('.token-row, .tokens-table tbody tr').count(),
      fleetRows: await page.locator('.fleet-row, .machine-row').count()
    };
    assert(
      Object.values(hubData).every((count) => count === 0),
      `the local page rendered hub data: ${JSON.stringify(hubData)}`
    );
    evidence.network = {
      requests: [...new Set(listeners.requests.map((request) => `${request.method} ${request.path}${request.search}`))].sort(),
      counts: Object.fromEntries([...counts].sort()),
      forbidden: [],
      closedProbes: closedProbes.map((entry) => ({ path: entry.path, status: entry.status, body: entry.body })),
      closedProbePaths: [...new Set(closedProbes.map((entry) => entry.path))].sort(),
      refusals: listeners.badResponses.map((entry) => `${entry.status} ${entry.method} ${entry.path}`),
      pageErrors: listeners.pageErrors,
      consoleErrors: listeners.consoleErrors
    };
    evidence.hubDataRendered = { ...hubData, rendered: false };

    state.phase = 'local:page-errors';
    assertPageErrors(listeners, localAllowedBad);

    // --- files: no control/token/session/store files, no rows from our probes ----------------
    state.phase = 'local:files';
    const files = walkFiles(dirs.data);
    const forbiddenNames = [
      'sessions.json',
      'entry-sessions.json',
      'tokens.json',
      'codes.json',
      'devices.json',
      'refresh.json',
      'operator.token',
      'audit.db',
      'console.json',
      'console-token.json',
      'login.code',
      'workspace-pin.json'
    ];
    const presentForbidden = files.filter((file) => forbiddenNames.includes(path.basename(file)));
    assert(presentForbidden.length === 0, `local data holds forbidden file(s): ${presentForbidden.join(', ')}`);
    assert(!files.some((file) => file.startsWith('control/')), 'local data holds a control/ directory');
    assert(!files.includes('token'), 'local data holds an install token file');
    const allowedFiles = new Set([
      'device.lock',
      'device.pid',
      'device.port',
      'identity.key',
      'record.db',
      'record.db-shm',
      'record.db-wal',
      'restarts.jsonl',
      'state.json',
      'events.jsonl'
    ]);
    const unexpectedFiles = files.filter((file) => !allowedFiles.has(file) && !file.startsWith('workspace/'));
    assert(unexpectedFiles.length === 0, `local data holds unexpected file(s): ${unexpectedFiles.join(', ')}`);
    const localEvents = readEvents(dirs.data);
    const auditLike = localEvents.filter(
      (row) =>
        row.kind === 'entry_route' ||
        row.kind === 'mcp' ||
        row.kind === 'denied' ||
        row.event === 'begin' ||
        row.event === 'end'
    );
    assert(auditLike.length === 0, `local events.jsonl holds audit row(s) from our probes: ${auditLike.slice(0, 4).map((row) => `${row.kind}/${row.event}/${row.tool}`).join(', ')}`);
    evidence.files = {
      files,
      forbiddenAbsent: forbiddenNames,
      controlDir: false,
      tokenFile: false,
      eventKinds: [...new Set(localEvents.map((row) => row.kind ?? row.event ?? 'event'))]
    };

    evidence.passed = true;
    return { passed: true, evidence, state };
  } catch (error) {
    const failure = await captureFailure({ state, page, listeners: state.listeners, error, dirs });
    return { passed: false, failure, evidence };
  } finally {
    if (browser) await browser.close().catch(() => {});
    if (child) await stopChild(child);
    if (state.listeners) {
      try {
        const localLog = path.join(dirs.logs, 'local.log');
        if (existsSync(localLog)) writeFileSync(path.join(OUT, 'local.log'), redact(readFileSync(localLog, 'utf8')));
      } catch {
        /* convenience */
      }
    }
    if (!KEEP) {
      try {
        rmSync(root, { recursive: true, force: true });
      } catch {
        /* best effort */
      }
    }
  }
}

/** First SSE events of a local `/events` response, bounded; the connection is then aborted. */
async function readSse(url, timeoutMs) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetch(url, { signal: controller.signal });
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let text = '';
    try {
      while (text.length < 4096 && !(text.includes('event: snapshot') && text.split('\n\n').length >= 2)) {
        const { value, done } = await reader.read();
        if (done) break;
        text += decoder.decode(value, { stream: true });
      }
    } catch (error) {
      // The abort below, or the stream ending after the snapshot, is not a read failure when the
      // snapshot already arrived.
      if (!text.includes('event: snapshot')) throw error;
    }
    try {
      controller.abort();
    } catch {
      /* already aborted */
    }
    return {
      status: response.status,
      headers: Object.fromEntries(response.headers.entries()),
      text
    };
  } finally {
    clearTimeout(timer);
  }
}

// ---------- failure capture, evidence, main --------------------------------------------------

/** Redacted tail of the hub/local events log, bounded. */
function eventsTail(dataDir, limit = 30) {
  try {
    return readEvents(dataDir)
      .slice(-limit)
      .map((row) => ({
        event: row.event,
        kind: row.kind,
        tool: row.tool,
        decision: row.decision,
        ok: row.ok,
        error_kind: row.error_kind,
        route: row.route,
        status: row.status,
        trace: row.trace,
        call: row.call,
        target: row.target
      }));
  } catch {
    return [];
  }
}

function logTail(file, limit = 1200) {
  try {
    return redact(tail(readFileSync(file, 'utf8'), limit));
  } catch {
    return null;
  }
}

/** Redacted entry-sessions.json facts (hashes stay, raw values never existed in it). */
function sessionsRedacted(dataDir) {
  try {
    const file = path.join(dataDir, 'entry-sessions.json');
    if (!existsSync(file)) return { present: false };
    const doc = JSON.parse(readFileSync(file, 'utf8'));
    return {
      present: true,
      schema: doc.schema,
      rows: Array.isArray(doc.rows)
        ? doc.rows.map((row) => ({
            id: row.id,
            refresh_hash_len: typeof row.refresh_hash === 'string' ? row.refresh_hash.length : null,
            csrf_len: typeof row.csrf === 'string' ? row.csrf.length : null,
            principal_id: row.principal_id,
            role: row.role,
            epoch: row.epoch
          }))
        : null,
      mode: modeOctal(file)
    };
  } catch (error) {
    return { present: true, error: redact(error.message) };
  }
}

async function captureFailure({ state, page, listeners, error, dirs }) {
  const message = redact(error?.message ?? String(error));
  const diagnosis = await pageDiagnosis(page);
  const screenshot = page ? await screenshotPath(page, path.join(OUT, `failure-${state.leg}.png`)) : null;
  let xtermRows = null;
  if (page) {
    xtermRows = await page
      .locator('.term-host .xterm-rows')
      .first()
      .textContent()
      .catch(() => null);
  }
  const failure = {
    leg: state.leg,
    phase: state.phase,
    message,
    at: new Date().toISOString(),
    fixtureRoot: KEEP ? state.dirs?.root ?? null : null,
    page: diagnosis,
    screenshot: screenshot ? path.relative(OUT, screenshot) : null,
    xtermRowsTail: xtermRows ? tail(redact(xtermRows), 400) : null,
    eventsTail: dirs?.data ? eventsTail(dirs.data) : [],
    terminalAudit: dirs?.data ? terminalAuditTail(dirs.data) : [],
    entrySessions: dirs?.data ? sessionsRedacted(dirs.data) : null,
    logTail: state.leg === 'hub' ? logTail(path.join(dirs.logs, 'hub.log')) : logTail(path.join(dirs.logs, 'local.log')),
    requests: listeners
      ? {
          count: listeners.requests.length,
          bad: listeners.badResponses.map((entry) => `${entry.status} ${entry.method} ${entry.path}${entry.search}`),
          recent: listeners.requests.slice(-20).map((entry) => `${entry.method} ${entry.path}${entry.search}`)
        }
      : null,
    pageErrors: listeners?.pageErrors ?? [],
    consoleErrors: listeners?.consoleErrors ?? []
  };
  jsonWrite(path.join(OUT, `failure-${state.leg}.json`), failure);
  console.error(`${SCRIPT}: FAIL — ${state.leg}:${state.phase} ${message}`);
  console.error(`${SCRIPT}: GATE:DEVICE FAIL ${state.leg}:${state.phase} ${message}`);
  return failure;
}

async function main() {
  const started = new Date().toISOString();
  const binary = ensureBinary();
  BIN = binary.bin;
  const evidence = {
    gate: 'device',
    version: 1,
    startedAt: started,
    releaseVersion: RELEASE_VERSION,
    fixtureRootPin: FIXTURE_ROOT_PIN,
    chromium: CHROMIUM,
    binary,
    args: { localOnly: !OPTIONS.hub, hubOnly: !OPTIONS.local },
    waitScale: WAIT_SCALE,
    keepFixtures: KEEP,
    artifacts: { root: OUT },
    host: hostFacts(),
    legs: {},
    failures: []
  };
  console.log(
    `${SCRIPT}: start ${started} — binary ${binary.bin} (${binary.built ? 'built' : 'prebuilt'}, pin verified), chromium ${CHROMIUM}, ` +
      `WAIT_SCALE ${WAIT_SCALE}, artifacts ${OUT}`
  );

  const failures = [];
  if (OPTIONS.hub) {
    const result = await runHubLeg();
    evidence.legs.hub = result.passed ? result.evidence : { ...result.evidence, passed: false, failure: result.failure };
    if (!result.passed) failures.push(result.failure);
  }
  if (OPTIONS.local) {
    const result = await runLocalLeg();
    evidence.legs.local = result.passed ? result.evidence : { ...result.evidence, passed: false, failure: result.failure };
    if (!result.passed) failures.push(result.failure);
  }

  const passed = failures.length === 0;
  evidence.passed = passed;
  evidence.failures = failures;
  evidence.endedAt = new Date().toISOString();
  evidence.durationMs = Date.parse(evidence.endedAt) - Date.parse(started);
  evidence.host.endLoadavg = os.loadavg();
  jsonWrite(path.join(OUT, 'evidence.json'), evidence);
  if (failures.length > 0) jsonWrite(path.join(OUT, 'failure.json'), failures);

  const hub = evidence.legs.hub;
  const local = evidence.legs.local;
  if (passed) {
    const fields = [];
    if (hub?.passed) {
      fields.push(
        `hub=${String(hub.fixture?.hubId ?? '').slice(0, 12)}`,
        `trace=${hub.pty?.trace ?? ''}`,
        `pty=${hub.pty?.sessionId ?? ''}`,
        'ingress=1',
        'pair=1',
        'marker=1',
        'work=1',
        `work_txn=${hub.workTxn?.txnId ?? ''}`,
        'files=1',
        'no_console=1',
        'no_sessions=1',
        'entry_sessions=hash_only'
      );
    }
    if (local?.passed) {
      fields.push(
        `local=1`,
        `scope=local`,
        `no_access=1`,
        `closed_routes=${local.closedRoutes?.count ?? 0}`,
        `no_stores=1`
      );
    }
    console.log(`GATE:DEVICE OK ${fields.join(' ')}`);
    console.log(`${SCRIPT}: PASS — evidence ${path.join(OUT, 'evidence.json')} (${evidence.durationMs} ms)`);
    process.exitCode = 0;
    return;
  }
  console.log(
    `${SCRIPT}: FAIL — ${failures.length} leg(s) failed: ${failures.map((failure) => `${failure.leg}:${failure.phase}`).join(', ')}; ` +
      `evidence ${path.join(OUT, 'evidence.json')}`
  );
  process.exitCode = 1;
}

// The device-gate contract is one build, one Chromium, one run; a failure to configure is exit 2
// (usageFail), and everything else is a leg's exit 1 or a pass. main() is the only entry point.
main().catch((error) => {
  console.error(`${SCRIPT}: fatal — ${redact(error?.stack ?? error?.message ?? String(error))}`);
  process.exitCode = 1;
});
