#!/usr/bin/env node
// gate-mcp-ui.mjs — end-to-end MCP-driven check of the local page and unattended operations.
//
// Drives our designed Summrise MCP (the hub/device `/mcp/all` fleet door by default, or a local
// `/mcp` install-token door) to: open the target machine's own local page in its browser
// capability, begin a task, run files/terminal/runs/browser operations under the automation
// default (no approval click), switch the page language through browser.click/eval, wait for the
// page's live task/window display, capture MCP browser.screenshot images of the page, verify the
// task/audit summary, and close everything. No human operator action is involved.
//
// Usage:
//   node scripts/gate-mcp-ui.mjs [--mcp-url URL] [--device ID] [--page-url URL]
//        [--token-file PATH | --token TOKEN | env SUMMRISE_FLEET_TOKEN]
//        [--hub-page URL] [--evidence DIR] [--keep-token]
//
// With no token, a single-device fleet token is minted through the hub page loopback API
// (same-origin, no operator login) and revoked at the end unless --keep-token is given. The token
// value is never printed or written to evidence.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';

const DEFAULT_DEVICE = 'fe209fc2c119e368ee8e36eeb211984e07ab99a4c867d984f71b23562f797d82'; // DESKTOP-84T3LIN
const DEFAULT_MCP_URL = process.env.SUMMRISE_MCP_URL || 'http://127.0.0.1:7737/mcp/all';
const DEFAULT_HUB_PAGE = process.env.SUMMRISE_HUB_PAGE || 'http://127.0.0.1:7737';
const DEFAULT_PAGE_URL = process.env.SUMMRISE_PAGE_URL || 'http://127.0.0.1:18080/';
const EVIDENCE_PARENT = '/mnt/build/lanes24/lf-evidence';
const DEFAULT_EVIDENCE = process.env.MCP_UI_EVIDENCE || (existsSync(EVIDENCE_PARENT)
  ? path.join(EVIDENCE_PARENT, 'next-phase-20261220', 'mcp-ui')
  : path.join(os.tmpdir(), 'summrise-mcp-ui-gate'));
const ESSENTIAL_TOOLS = [
  'task.begin', 'task.update', 'task.end', 'task.status', 'task.list',
  'terminal.create', 'terminal.write', 'terminal.read', 'terminal.close',
  'files.mkdir', 'files.write', 'files.read',
  'runs.exec',
  'browser.open', 'browser.eval', 'browser.click', 'browser.screenshot', 'browser.close',
  'host.facts', 'state.get'
];

function parseArgs(argv) {
  const args = {
    mcpUrl: DEFAULT_MCP_URL, hubPage: DEFAULT_HUB_PAGE, device: DEFAULT_DEVICE,
    pageUrl: null, token: null, tokenFile: null, evidence: DEFAULT_EVIDENCE,
    keepToken: false, help: false
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const next = () => { i += 1; if (i >= argv.length) throw new Error(`${arg} needs a value`); return argv[i]; };
    if (arg === '--help' || arg === '-h') args.help = true;
    else if (arg === '--mcp-url') args.mcpUrl = next();
    else if (arg === '--hub-page') args.hubPage = next();
    else if (arg === '--device') args.device = next();
    else if (arg === '--page-url') args.pageUrl = next();
    else if (arg === '--token') args.token = next();
    else if (arg === '--token-file') args.tokenFile = next();
    else if (arg === '--evidence') args.evidence = next();
    else if (arg === '--keep-token') args.keepToken = true;
    else throw new Error(`unknown argument ${arg}`);
  }
  args.mcpUrl = args.mcpUrl.replace(/\/+$/, '');
  args.hubPage = args.hubPage.replace(/\/+$/, '');
  args.evidence = path.resolve(args.evidence);
  return args;
}

const args = parseArgs(process.argv.slice(2));
if (args.help) {
  console.log('usage: node scripts/gate-mcp-ui.mjs [--mcp-url URL] [--device ID] [--page-url URL] [--token-file PATH|--token TOKEN] [--hub-page URL] [--evidence DIR] [--keep-token]');
  process.exit(0);
}
mkdirSync(args.evidence, { recursive: true });
const fleetMode = /\/mcp\/all$/.test(args.mcpUrl);
let token = null;
let minted = null;
let seq = 0;
let sessionId = null;
const steps = [];
const report = {
  startedAt: new Date().toISOString(), mcpUrl: args.mcpUrl, fleetMode, device: args.device,
  pageUrl: args.pageUrl, evidence: args.evidence, steps, screenshots: [], checks: {}, passed: false
};
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
function assert(condition, message) { if (!condition) throw new Error(message); }
function short(value, max = 240) {
  const s = typeof value === 'string' ? value : JSON.stringify(value);
  return s.length > max ? `${s.slice(0, max)}…` : s;
}
function writeReport() {
  report.finishedAt = new Date().toISOString();
  writeFileSync(path.join(args.evidence, 'mcp-ui-gate-report.json'), JSON.stringify(report, null, 2));
}

async function resolveToken() {
  if (args.token) return { value: args.token, source: 'arg' };
  if (args.tokenFile) return { value: readFileSync(args.tokenFile, 'utf8').trim(), source: `file:${args.tokenFile}` };
  if (process.env.SUMMRISE_FLEET_TOKEN) return { value: process.env.SUMMRISE_FLEET_TOKEN.trim(), source: 'env:SUMMRISE_FLEET_TOKEN' };
  if (!fleetMode) throw new Error('a local /mcp token is required: pass --token-file or --token');
  const name = `gate-mcp-ui-${Date.now()}`;
  const response = await fetch(`${args.hubPage}/api/group/tokens`, {
    method: 'POST',
    headers: { 'content-type': 'application/json', origin: args.hubPage },
    body: JSON.stringify({ name, device_ids: [args.device], allow_destructive: true }),
    signal: AbortSignal.timeout(15000)
  });
  const body = await response.text();
  assert(response.ok, `mint token failed: HTTP ${response.status} ${short(body)}`);
  const parsed = JSON.parse(body);
  assert(typeof parsed.token === 'string' && parsed.token !== '', 'mint token answer has no token');
  minted = { id: parsed.token_record?.id ?? null, name };
  return { value: parsed.token, source: `minted:${name}` };
}

async function rpc(method, params, timeoutMs = 120000) {
  const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream' };
  if (token) headers.Authorization = `Bearer ${token}`;
  if (sessionId) headers['mcp-session-id'] = sessionId;
  const response = await fetch(args.mcpUrl, {
    method: 'POST', headers,
    body: JSON.stringify({ jsonrpc: '2.0', id: ++seq, method, params }),
    signal: AbortSignal.timeout(timeoutMs)
  });
  const responseSession = response.headers.get('mcp-session-id');
  if (responseSession) sessionId = responseSession;
  const raw = await response.text();
  assert(response.ok, `${method} HTTP ${response.status}: ${short(raw, 400)}`);
  let data;
  try { data = JSON.parse(raw); } catch {
    const lines = raw.split(/\r?\n/).filter((line) => line.startsWith('data:'));
    data = JSON.parse(lines[lines.length - 1].slice(5).trim());
  }
  if (data.error) throw new Error(`${method} JSON-RPC error ${data.error.code}: ${data.error.message}`);
  return data.result;
}

async function tool(name, toolArgs = {}, { timeoutMs = 120000, optional = false, planStep } = {}) {
  const started = Date.now();
  const fullArgs = { ...toolArgs };
  if (fleetMode) fullArgs.device = toolArgs.device ?? args.device;
  const params = { name, arguments: fullArgs };
  if (planStep !== undefined) params._meta = { summrise: { plan_step: planStep } };
  let result;
  try {
    result = await rpc('tools/call', params, timeoutMs);
  } catch (error) {
    if (optional) {
      steps.push({ tool: name, planStep, ok: false, ms: Date.now() - started, error: short(String(error.message ?? error), 300) });
      return { ok: false, text: String(error.message ?? error), images: [], raw: null };
    }
    throw error;
  }
  const content = Array.isArray(result.content) ? result.content : [];
  const text = content.filter((entry) => entry.type === 'text').map((entry) => entry.text ?? '').join('\n');
  const images = content.filter((entry) => entry.type === 'image' && typeof entry.data === 'string');
  const ok = result.isError !== true;
  steps.push({ tool: name, planStep, ok, ms: Date.now() - started, isError: result.isError === true, result: short(text.replace(/\s+/g, ' '), 180) });
  if (!ok && !optional) throw new Error(`${name}: ${short(text, 600)}`);
  return { ok, text, images, raw: result };
}

function parseJsonText(text) {
  try { return JSON.parse(text); } catch { return null; }
}
function evalValue(text) {
  const parsed = parseJsonText(text);
  if (parsed && typeof parsed === 'object' && 'value' in parsed) return parsed.value;
  return parsed ?? text;
}
async function evalPage(expression) {
  const result = await tool('browser.eval', { target: pageTarget, expression });
  return evalValue(result.text);
}
async function screenshotPage(name) {
  const result = await tool('browser.screenshot', { target: pageTarget });
  assert(result.ok && result.images.length > 0, `${name}: browser.screenshot returned no image content block`);
  const image = result.images[0];
  const file = path.join(args.evidence, name);
  writeFileSync(file, Buffer.from(image.data, 'base64'));
  const meta = parseJsonText(result.text) ?? result.text;
  report.screenshots.push({ file, mime: image.mimeType ?? 'image/png', meta });
  return { file, meta };
}

let pageTarget = null;
let taskId = null;
let taskEnded = false;
async function main() {
  const resolved = await resolveToken();
  token = resolved.value;
  report.tokenSource = resolved.source;

  const init = await rpc('initialize', {
    protocolVersion: '2025-03-26', capabilities: {},
    clientInfo: { name: 'summrise-gate-mcp-ui', version: '1.0' }
  });
  const catalog = fleetMode ? await rpc('tools/list', { arguments: { device: args.device } }) : await rpc('tools/list', {});
  const toolNames = (catalog.tools ?? []).map((entry) => entry.name);
  const missing = ESSENTIAL_TOOLS.filter((name) => !toolNames.includes(name));
  report.server = { name: init.serverInfo?.name ?? null, version: init.serverInfo?.version ?? null, instructions: short(init.instructions ?? '', 400) };
  report.tools = { count: toolNames.length, names: toolNames };
  assert(missing.length === 0, `MCP catalogue is missing required tools: ${missing.join(', ')}`);

  const stamp = new Date().toISOString().replace(/[-:.TZ]/g, '').slice(0, 14);
  const taskTitle = process.env.GATE_TASK_TITLE || `MCP UI gate ${stamp}`;
  report.taskTitle = taskTitle;
  const beginText = await tool('task.begin', {
    title: taskTitle,
    plan: ['Open this machine\'s local page', 'Exercise terminal, files, runs and browser through MCP', 'Verify page display and finish']
  });
  const begun = parseJsonText(beginText.text);
  taskId = begun?.task_id;
  assert(typeof taskId === 'string' && taskId !== '', `task.begin returned no task_id: ${short(beginText.text)}`);
  report.taskId = taskId;
  report.checks.taskCreated = true;

  // 1) Open this machine's own local page through the browser capability, then verify it is ours.
  const pageCandidates = args.pageUrl ? [args.pageUrl] : ['http://127.0.0.1:18080/', 'http://127.0.0.1:18090/'];
  let opened = null;
  for (const candidate of pageCandidates) {
    const result = await tool('browser.open', { url: candidate }, { optional: true, timeoutMs: 60000, planStep: 0 });
    if (result.ok) {
      const parsed = parseJsonText(result.text);
      if (parsed?.target) { opened = { url: candidate, target: parsed.target }; break; }
    }
  }
  assert(opened !== null, `could not open the local page (tried ${pageCandidates.join(', ')})`);
  pageTarget = opened.target;
  report.page = { url: opened.url, target: pageTarget };
  await tool('browser.navigate', { target: pageTarget, url: opened.url }, { optional: true, planStep: 0 });
  let shellReady = false;
  for (let i = 0; i < 80; i += 1) {
    const probe = await evalPage('JSON.stringify({ready: document.readyState, shell: !!document.querySelector("[data-lf-shell]"), title: document.title})');
    const value = typeof probe === 'string' ? parseJsonText(probe) : probe;
    if (value?.shell) { shellReady = true; break; }
    await sleep(150);
  }
  assert(shellReady, 'the MCP-opened page did not render [data-lf-shell]');
  // A fresh device profile shows the first-run card; get through it through the same MCP browser.
  const onboarding = await evalPage(`!!document.querySelector('[data-lf-onboarding]')`);
  if (onboarding === true) {
    await tool('browser.click', { target: pageTarget, selector: '[data-lf-onboard-use-alone]' }, { planStep: 0 });
    let onboarded = false;
    for (let i = 0; i < 50; i += 1) {
      if ((await evalPage(`!document.querySelector('[data-lf-onboarding]')`)) === true) { onboarded = true; break; }
      await sleep(100);
    }
    assert(onboarded, 'browser.click on the first-run "Use this machine only" choice did not dismiss onboarding');
    report.page.onboardedViaMcp = true;
  }
  const baseline = await evalPage(`JSON.stringify({
    title: document.title, hash: location.hash,
    shell: document.querySelector('[data-lf-shell]')?.getAttribute('data-lf-shell'),
    windows: [...document.querySelectorAll('[data-lf-window]')].map((e) => e.getAttribute('data-lf-window')),
    idle: !!document.querySelector('[data-lf-desktop-idle="true"]'),
    locale: document.querySelector('[data-lf-locale].on')?.getAttribute('data-lf-locale') ?? null,
    body: document.body.innerText.slice(0, 600)
  })`);
  report.page.baseline = typeof baseline === 'string' ? parseJsonText(baseline) : baseline;
  await screenshotPage('page-before.png');

  // 2) Files: mkdir + write + read a unique marker file under the files root.
  const dir = `mcp-ui-gate-${stamp}`;
  const notePath = `${dir}/note.txt`;
  const noteMarker = `mcp-ui-gate ok ${stamp}`;
  await tool('files.mkdir', { path: dir }, { planStep: 1 });
  await tool('files.write', { path: notePath, content: `${noteMarker}\n` }, { planStep: 1 });
  const readBack = await tool('files.read', { path: notePath }, { planStep: 1 });
  assert(readBack.text.includes(noteMarker), `files.read did not return the written marker: ${short(readBack.text)}`);
  report.checks.files = { dir, path: notePath, marker: noteMarker, readBack: true };

  // 3) Terminal: create a real pty, write a command, read the marker, close it.
  const created = await tool('terminal.create', { kind: 'pty', cols: 100, rows: 30 }, { planStep: 1 });
  const createdJson = parseJsonText(created.text);
  const terminalId = createdJson?.id ?? createdJson?.session_id ?? createdJson?.session?.id;
  assert(typeof terminalId === 'string' && terminalId !== '', `terminal.create returned no id: ${short(created.text)}`);
  const termMarker = 'mcp-terminal-ok';
  await tool('terminal.write', { id: terminalId, data: `echo ${termMarker}\n` }, { planStep: 1 });
  let termText = '';
  for (let i = 0; i < 12; i += 1) {
    const read = await tool('terminal.read', { id: terminalId, wait_ms: 1000, cursor: 0 }, { planStep: 1 });
    termText += read.text;
    if (termText.includes(termMarker)) break;
    await sleep(200);
  }
  assert(termText.includes(termMarker), `terminal.read never showed ${termMarker}: ${short(termText, 500)}`);
  await tool('terminal.close', { id: terminalId }, { planStep: 1 });
  report.checks.terminal = { id: terminalId, marker: termMarker, readBack: true };

  // 4) Runs: execute a short cross-platform command and read its output.
  const factsText = await tool('host.facts', {}, { planStep: 1 });
  const facts = parseJsonText(factsText.text) ?? {};
  const isWindows = /win/i.test(facts.os?.name ?? facts.os?.release ?? facts.os ?? '') || /win/i.test(facts.machine ?? '');
  report.deviceOs = isWindows ? 'windows' : 'unix';
  const runMarker = 'mcp-run-ok';
  let runArgs;
  if (isWindows) {
    runArgs = { command: 'cmd', args: ['/c', `echo ${runMarker}`], shell: false, timeout_ms: 20000 };
  } else {
    runArgs = { command: '/bin/sh', args: ['-c', `echo ${runMarker}`], shell: false, timeout_ms: 20000 };
  }
  const run = await tool('runs.exec', runArgs, { planStep: 1 });
  assert(run.text.includes(runMarker), `runs.exec output missing ${runMarker}: ${short(run.text)}`);
  report.checks.runs = { marker: runMarker, output: short(run.text, 300) };

  // 5) Browser interaction with the page itself: language switch through browser.click/eval.
  const switchPresent = await evalPage(`!!document.querySelector('[data-lf-locale-switch]')`);
  if (switchPresent === true) {
    await tool('browser.click', { target: pageTarget, selector: '[data-lf-locale="zh"]' }, { planStep: 1 });
    let zhOn = false;
    for (let i = 0; i < 30; i += 1) {
      if ((await evalPage(`document.querySelector('[data-lf-locale="zh"]')?.classList.contains('on') === true`)) === true) { zhOn = true; break; }
      await sleep(100);
    }
    assert(zhOn, 'browser.click on [data-lf-locale="zh"] did not switch the page to Chinese');
    const zhTitle = await evalPage('document.title');
    await tool('browser.click', { target: pageTarget, selector: '[data-lf-locale="en"]' }, { planStep: 1 });
    let enOn = false;
    for (let i = 0; i < 30; i += 1) {
      if ((await evalPage(`document.querySelector('[data-lf-locale="en"]')?.classList.contains('on') === true`)) === true) { enOn = true; break; }
      await sleep(100);
    }
    assert(enOn, 'browser.click on [data-lf-locale="en"] did not switch the page back to English');
    report.checks.pageInteraction = { localeSwitch: true, zhTitle: short(zhTitle, 100), backToEnglish: true };
  } else {
    report.checks.pageInteraction = { localeSwitch: false, note: 'page build has no locale switch' };
  }

  // 6) The live page must show this task and its real windows after the operations.
  let shown = null;
  for (let i = 0; i < 80; i += 1) {
    const probe = await evalPage(`JSON.stringify({
      title: document.title,
      windows: [...document.querySelectorAll('[data-lf-window]')].map((e) => e.getAttribute('data-lf-window')),
      tabs: [...document.querySelectorAll('[data-lf-window-tab]')].map((e) => e.getAttribute('data-lf-window-tab')),
      approvalCards: document.querySelectorAll('[data-lf-approval]').length,
      missionOpen: !!document.querySelector('[data-lf-mission="true"]'),
      ops: (document.querySelector('[data-lf-ops]')?.innerText ?? '').slice(0, 500),
      body: document.body.innerText.slice(0, 1200),
      locale: document.querySelector('[data-lf-locale].on')?.getAttribute('data-lf-locale') ?? null
    })`);
    const value = typeof probe === 'string' ? parseJsonText(probe) : probe;
    if (value && value.body.includes(taskTitle) && value.windows.length >= 1) { shown = value; break; }
    await sleep(200);
  }
  assert(shown !== null, `page did not show task "${taskTitle}" with at least one real window (last body: ${short((await evalPage('document.body.innerText.slice(0, 500)')), 500)})`);
  assert(shown.approvalCards === 0, `automation default left ${shown.approvalCards} pending approval card(s) on the page`);
  report.page.after = {
    title: shown.title, windows: shown.windows, tabs: shown.tabs, approvalCards: shown.approvalCards,
    locale: shown.locale, ops: short(shown.ops, 500), body: short(shown.body, 800)
  };
  await screenshotPage('page-after.png');
  report.checks.pageDisplay = { taskTitleVisible: true, windows: shown.windows, approvalCards: 0 };

  // 7) Task summary/audit before ending: the task is running, has calls, and no approval rows.
  const statusText = await tool('task.status', { task_id: taskId });
  const status = parseJsonText(statusText.text) ?? {};
  report.taskStatus = { state: status.state ?? status.status?.state ?? null, calls: status.calls ?? null, approvals: status.approvals ?? null };
  const snapshotText = await tool('state.get', {});
  const snapshot = parseJsonText(snapshotText.text) ?? {};
  const events = Array.isArray(snapshot.events) ? snapshot.events : [];
  const ourTools = new Set(events.filter((event) => event?.task_id === taskId).map((event) => event.tool).filter(Boolean));
  const approvalEvents = events.filter((event) => event?.task_id === taskId && /approval/i.test(String(event.event ?? event.kind ?? '')));
  report.audit = { eventCount: events.length, taskToolsSeen: [...ourTools].sort(), approvalEvents: approvalEvents.length, slice: 'state.get recent events (bounded)' };
  for (const required of ['files.write', 'terminal.write', 'runs.exec', 'browser.screenshot']) {
    assert(steps.some((step) => step.tool === required && step.ok), `MCP call ${required} did not succeed`);
  }
  assert(events.length > 0, 'state.get returned no journal events');
  assert(ourTools.size > 0, 'state.get events did not include any call from this task');
  assert(approvalEvents.length === 0, `automation default still produced approval events: ${approvalEvents.length}`);

  // 8) Cleanup and end: close the page/terminal through MCP, remove the temp dir, end the task.
  if (isWindows) {
    await tool('runs.exec', { command: 'cmd', args: ['/c', `rmdir /s /q ${dir}`], shell: false, timeout_ms: 15000 }, { optional: true });
  } else {
    await tool('runs.exec', { command: '/bin/sh', args: ['-c', `rm -rf ${dir}`], shell: false, timeout_ms: 15000 }, { optional: true });
  }
  await tool('browser.close', { target: pageTarget }, { optional: true });
  const endText = await tool('task.end', { task_id: taskId, outcome: 'completed', reason: 'MCP UI gate completed' });
  taskEnded = true;
  const ended = parseJsonText(endText.text) ?? {};
  report.taskEnd = {
    state: ended.state ?? null, calls: ended.calls ?? null, approvals: ended.approvals ?? null,
    failures: ended.failures ?? null, refusals: ended.refusals ?? null, sessions: ended.sessions ?? null
  };
  assert(ended.state === 'completed', `task.end state was ${JSON.stringify(ended.state)}`);
  assert(ended.approvals === 0, `task.end reports ${ended.approvals} approvals; automation default must not ask`);
  assert((ended.failures ?? 0) === 0, `task.end reports ${ended.failures} failed calls`);
  assert((ended.calls ?? 0) >= 8, `task.end reports only ${ended.calls} calls`);
  report.checks.taskEnded = { state: ended.state, calls: ended.calls, approvals: ended.approvals, failures: ended.failures };
  report.passed = true;
}

try {
  await main();
  console.log(`PASS mcp-ui: ${report.taskId} · ${report.tools?.count ?? 0} tools · windows=${report.page?.after?.windows?.join(',') ?? '?'} · screenshots=${report.screenshots.length}`);
} catch (error) {
  report.error = String(error?.stack ?? error).slice(0, 1600);
  console.error(`FAIL mcp-ui: ${error?.message ?? error}`);
  if (taskId && !taskEnded) {
    try { await tool('task.end', { task_id: taskId, outcome: 'aborted', reason: 'MCP UI gate failed before completion' }, { optional: true, timeoutMs: 15000 }); } catch { /* best-effort cleanup */ }
  }
  if (pageTarget) {
    try { await screenshotPage('page-failure.png'); } catch { /* best-effort */ }
    try { await tool('browser.close', { target: pageTarget }, { optional: true, timeoutMs: 10000 }); } catch { /* best-effort */ }
  }
  process.exitCode = 1;
} finally {
  if (minted && !args.keepToken) {
    try {
      const response = await fetch(`${args.hubPage}/api/group/tokens/${encodeURIComponent(minted.id)}`, {
        method: 'DELETE', headers: { origin: args.hubPage }, signal: AbortSignal.timeout(10000)
      });
      report.mintedTokenRevoked = response.ok;
      if (!response.ok) report.mintedTokenRevokeError = `HTTP ${response.status}`;
    } catch (error) {
      report.mintedTokenRevoked = false;
      report.mintedTokenRevokeError = String(error?.message ?? error);
    }
  }
  writeReport();
}
