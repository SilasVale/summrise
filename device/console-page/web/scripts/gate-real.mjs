#!/usr/bin/env node
// gate-real.mjs — real-device gate for the Option D page (no fixture).
//
// Boots a real `summrise-device` binary on a loopback port with fresh `--install`/`--data`
// directories and a fixed install token, then drives the committed page in Chromium while a
// real MCP client (the same `/mcp` surface an AI client uses) starts a task, opens a terminal,
// waits for a real approval, pauses/resumes, takes over/hands back and ends it. Leg `access`
// then opens the real Access sheet against `/api/local/clients`, `/api/local/clients/profile`
// and `/api/local/approvals/policy`, checking the audit rows the device writes to
// `<data>/events.jsonl`. Leg `c1` exercises the page's own MCP door (a page transaction, not the
// AI door): Files reads and saves a file over 64 KiB through the legacy Files page, and the
// handed-over Browser pane opens a local page and renders its screenshot; the Screen page is
// checked too and reports honestly when this host has no signed-in desktop helper.
//
// Unlike gate-local.mjs there is no in-process fixture: every response and SSE stream comes
// from the device binary under test. It needs a built binary:
//
//   node scripts/gate-real.mjs --device-bin /path/to/summrise-device [--only local,access,c1]
//        [--evidence DIR] [--keep]
import { chromium } from '../../../../tools/playwright/node_modules/playwright-core/index.mjs';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const DIST_INDEX = process.env.LOCAL_GATE_DIST ? path.resolve(process.env.LOCAL_GATE_DIST) : path.join(WEB, 'dist', 'index.html');
const DEFAULT_EVIDENCE = '/mnt/build/lanes24/lf-evidence/final-ui-mcp/gates/page-real';
const TOKEN = '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef';
const TITLE = '修复 checkout 布局';
const PLAN = ['打开 checkout 页面', '运行本地构建', '验证结果页'];

function findChromium() {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  const candidates = [];
  try { candidates.push(chromium.executablePath()); } catch { /* no playwright answer */ }
  const cache = path.join(os.homedir(), '.cache', 'ms-playwright');
  try {
    for (const revision of readdirSync(cache).filter((e) => /^chromium-\d+$/.test(e)).sort((a, b) => Number(b.split('-')[1]) - Number(a.split('-')[1]))) {
      candidates.push(path.join(cache, revision, 'chrome-linux64', 'chrome'));
      candidates.push(path.join(cache, revision, 'chrome-linux', 'chrome'));
    }
  } catch { /* no cache */ }
  return candidates.find((candidate) => existsSync(candidate)) || chromium.executablePath();
}
function chromeForDevice() {
  if (process.env.SUMMRISE_CHROME && existsSync(process.env.SUMMRISE_CHROME)) return process.env.SUMMRISE_CHROME;
  try {
    return findChromium();
  } catch {
    return null;
  }
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}
function assertEqual(actual, expected, message) {
  if (actual !== expected) throw new Error(`${message}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
}
async function waitFor(condition, options = {}) {
  const timeout = options.timeout ?? 12000;
  const label = options.label ?? 'condition';
  const started = Date.now();
  let lastError = null;
  for (;;) {
    try {
      if (await condition()) return;
    } catch (error) {
      lastError = error;
    }
    if (Date.now() - started > timeout) throw new Error(`timeout waiting for ${label}${lastError ? `: ${lastError.message}` : ''}`);
    await new Promise((resolve) => setTimeout(resolve, 80));
  }
}
function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

// ── Real device process ───────────────────────────────────────────────────────────────────────
async function bootDevice(binary, workRoot, env = {}) {
  const dir = mkdtempSync(path.join(workRoot, 'device-'));
  const install = path.join(dir, 'install');
  const data = path.join(dir, 'data');
  mkdirSync(install, { recursive: true });
  mkdirSync(data, { recursive: true });
  writeFileSync(path.join(data, 'token'), TOKEN, { mode: 0o600 });
  const port = await freePort();
  const logPath = path.join(dir, 'device.log');
  const logFd = await import('node:fs').then((m) => m.openSync(logPath, 'w'));
  const child = spawn(binary, ['--install', install, '--data', data, '--port', String(port)], { stdio: ['ignore', logFd, logFd], env: { ...process.env, ...env } });
  let exited = null;
  child.once('exit', (code, signal) => { exited = { code, signal }; });
  const base = `http://127.0.0.1:${port}`;
  const started = Date.now();
  for (;;) {
    if (exited !== null) {
      throw new Error(`device exited before serving (code ${exited.code}, signal ${exited.signal}); log: ${readFileSync(logPath, 'utf8').slice(0, 1200)}`);
    }
    try {
      const response = await fetch(`${base}/api/health`, { signal: AbortSignal.timeout(800) });
      if (response.ok) break;
    } catch { /* not up yet */ }
    if (Date.now() - started > 20000) throw new Error(`device did not become healthy on ${base}; log: ${readFileSync(logPath, 'utf8').slice(0, 1200)}`);
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const auditPath = path.join(data, 'events.jsonl');
  const auditRows = () => {
    if (!existsSync(auditPath)) return [];
    return readFileSync(auditPath, 'utf8').split('\n').filter((line) => line.trim() !== '').map((line) => { try { return JSON.parse(line); } catch { return null; } }).filter((row) => row !== null);
  };
  return {
    base, port, dir, install, data, logPath, auditPath, auditRows,
    close: async () => {
      if (exited === null) {
        child.kill('SIGTERM');
        const killed = Date.now();
        while (exited === null && Date.now() - killed < 4000) await new Promise((resolve) => setTimeout(resolve, 50));
        if (exited === null) child.kill('SIGKILL');
      }
      try { (await import('node:fs')).closeSync(logFd); } catch { /* closed */ }
    }
  };
}

// ── A real MCP client over POST /mcp (Bearer install token, SSE responses) ───────────────────
class McpClient {
  constructor(base, token = TOKEN) {
    this.base = base;
    this.token = token;
    this.sessionId = null;
    this.nextId = 0;
  }
  async rpc(method, params = {}, options = {}) {
    const body = { jsonrpc: '2.0', method, params };
    if (!options.notify) body.id = ++this.nextId;
    const response = await fetch(`${this.base}/mcp`, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${this.token}`,
        'content-type': 'application/json',
        accept: 'application/json, text/event-stream',
        ...(this.sessionId ? { 'mcp-session-id': this.sessionId } : {})
      },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(options.timeoutMs ?? 15000)
    });
    const sid = response.headers.get('mcp-session-id');
    if (sid) this.sessionId = sid;
    const text = await response.text();
    if (options.notify) return { status: response.status };
    for (const line of text.split('\n')) {
      if (!line.startsWith('data: ')) continue;
      try {
        const frame = JSON.parse(line.slice(6));
        if (frame.id === body.id) return frame;
      } catch { /* keep scanning */ }
    }
    throw new Error(`MCP ${method}: no JSON-RPC answer (HTTP ${response.status}): ${text.slice(0, 300)}`);
  }
  async initialize(clientInfo = { name: 'harness-0.4.0', version: '0.4.0' }) {
    const answer = await this.rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo });
    await this.rpc('notifications/initialized', {}, { notify: true }).catch(() => {});
    return answer;
  }
  async tools() {
    const answer = await this.rpc('tools/list', {});
    return answer.result?.tools ?? [];
  }
  /** Start a tools/call without awaiting the approval; returns a promise for the final result. */
  call(name, args, options = {}) {
    const params = { name, arguments: args };
    if (options.meta !== undefined) params._meta = options.meta;
    return this.rpc('tools/call', params, { timeoutMs: options.timeoutMs ?? 20000 });
  }
  text(result) {
    return (result?.result?.content ?? []).map((item) => (item.type === 'text' ? item.text : `[${item.type}]`)).join('\n');
  }
}

function metaOf(taskId, step) {
  return { summrise: { task: taskId, plan_step: step } };
}

// ── Browser bookkeeping ──────────────────────────────────────────────────────────────────────
async function openPage(browser, base, viewport) {
  const context = await browser.newContext({ viewport: viewport ?? { width: 1600, height: 896 } });
  const page = await context.newPage();
  const requests = [];
  const responses = [];
  const consoleErrors = [];
  const external = [];
  page.on('request', (request) => {
    const url = request.url();
    if (!url.startsWith('http://127.0.0.1') && !url.startsWith('data:') && !url.startsWith('blob:')) { external.push(url); return; }
    if (url.startsWith(base)) requests.push({ method: request.method(), path: url.slice(base.length), body: request.postData() ?? null });
  });
  page.on('console', (message) => { if (message.type() === 'error') consoleErrors.push(message.text()); });
  page.on('pageerror', (error) => consoleErrors.push(`pageerror: ${error.message}`));
  page.on('response', (response) => {
    const url = response.url();
    if (response.request().method() === 'GET' || !url.startsWith(base)) return;
    if (!/\/api\/local\/(operator|approvals|clients)/.test(url)) return;
    const entry = { method: response.request().method(), path: url.slice(base.length), status: response.status(), body: '' };
    responses.push(entry);
    response.text().then((text) => { entry.body = text.slice(0, 300); }).catch(() => {});
  });
  return { context, page, requests, responses, consoleErrors, external };
}
const countOf = (requests, method, pathname) => requests.filter((entry) => entry.method === method && entry.path.split('?')[0] === pathname).length;

// ── Leg `local`: onboarding, real task/approval/observe/pause/takeover/handback/end ─────────
async function runLocalLeg(browser, device, evidenceDir) {
  const opened = await openPage(browser, device.base);
  const { context, page, requests, responses, consoleErrors, external } = opened;
  const evidence = {};
  const mcp = new McpClient(device.base);
  try {
    await page.goto(device.base + '/', { waitUntil: 'domcontentloaded' });
    await waitFor(() => page.locator('[data-lf-onboarding]').isVisible(), { label: 'real onboarding card' });
    const onboardingText = await page.locator('[data-lf-onboarding]').innerText();
    for (const needle of ['这台机器已就绪', '仅使用本机', '创建群组', '加入群组']) assert(onboardingText.includes(needle), `onboarding text ${JSON.stringify(needle)}`);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'real-onboarding-1600x896.png') });
    await page.getByRole('button', { name: /仅使用本机/ }).click();
    await waitFor(() => page.evaluate(() => document.querySelector('[data-lf-shell]')?.getAttribute('data-onboarding') === 'false'), { label: 'onboarding done' });
    await waitFor(() => page.evaluate(() => document.querySelector('[data-lf-shell]')?.getAttribute('data-group-state') === 'local'), { label: 'local shell' });

    // Empty state against the real (task-less) runtime.
    await waitFor(() => page.locator('[data-lf-ops-empty]').isVisible(), { label: 'real no-task state' });
    const emptyText = await page.locator('[data-lf-ops]').innerText();
    assert(emptyText.includes('当前没有 AI 任务'), `empty ops: ${emptyText.slice(0, 120)}`);
    assert(await page.locator('[data-lf-view-access]').isVisible(), 'view-access entry in the empty state');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'real-empty-1600x896.png') });
    assertEqual(await countOf(requests, 'GET', '/api/group/fleet'), 0, 'no Fleet read on a non-joined machine');
    assertEqual(await countOf(requests, 'GET', '/api/local/tasks'), 1, 'tasks list read once at boot');
    assertEqual(await countOf(requests, 'GET', '/api/local/operator'), 1, 'operator snapshot read once at boot');
    assertEqual(await countOf(requests, 'GET', '/api/local/observe'), 0, 'no observe stream without a task');

    // A real AI client starts a task after the page is already open: the page must pick it up.
    await mcp.initialize();
    const begin = await mcp.call('task.begin', { key: 'real-page-1', title: TITLE, plan: PLAN });
    const taskId = JSON.parse(mcp.text(begin)).task_id;
    evidence.taskId = taskId;
    await waitFor(async () => (await page.locator('[data-lf-task-chip]').innerText()).includes(TITLE), { label: 'new real task auto-selected on the open page' });
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('AI 正在操作'), { label: 'live chip AI 正在操作' });
    await waitFor(async () => (await page.locator('[data-lf-ops]').innerText()).includes('打开 checkout 页面'), { label: 'plan steps from task.begin' });
    // The real runtime titles an unbound call in English (`Start task`); the Chinese workbench
    // derives the title from its own grammar when the server title has no Chinese.
    await waitFor(async () => (await page.locator('[data-lf-ops]').innerText()).includes('开始任务'), { label: 'unbound task.begin call shows 开始任务' });
    assert(!(await page.locator('[data-lf-ops]').innerText()).includes('Start task'), 'real English Start task title is not shown');

    // A plan-bound terminal session (plan_step 0) opens the real observation stream.
    const term = await mcp.call('terminal.create', { kind: 'pty', cols: 100, rows: 24, goal: 'real page observation' }, { meta: metaOf(taskId, 0) });
    const termId = JSON.parse(mcp.text(term)).id;
    await waitFor(() => countOf(requests, 'GET', '/api/local/observe') === 1, { label: 'local observe stream opened' });
    // Observation is source-driven: the stream opens when the task is selected and the terminal
    // session appears in the ready/frames; its shell prompt frame arrives with the first output
    // (checked after the approved write below), so here we only assert the ready state.
    await waitFor(async () => (await page.locator('[data-lf-window="terminal"]').innerText()).includes('只读观察 · 终端会话 #1'), { label: 'real terminal observation window ready' });
    assert((await page.locator('body').innerText()).includes('更新于'), 'observation ready timestamp shown');
    await page.waitForTimeout(300);
    await page.screenshot({ path: path.join(evidenceDir, 'real-task-live-1600x896.png') });

    // A read-only call bound to plan step 1 completes and advances the plan.
    const list = await mcp.call('files.list', { path: '' }, { meta: metaOf(taskId, 1) });
    assertEqual(list.result?.isError, false, 'files.list succeeded');
    await waitFor(async () => (await page.locator('[data-lf-plan]').innerText()).includes('2 / 3'), { label: 'plan shows 2 / 3 after plan_step 0 and 1' });

    // The ask call: terminal.write is in the real default ask list and the local page is present.
    const ask = mcp.call('terminal.write', { id: termId, data: 'echo real-page-ok\n' }, { meta: metaOf(taskId, 1), timeoutMs: 90000 });
    await waitFor(() => page.locator('[data-lf-approval]').isVisible(), { label: 'real pending approval card' });
    const pendingAnswer = await (await fetch(`${device.base}/api/local/approvals?task_id=${encodeURIComponent(taskId)}`)).json();
    const pending = pendingAnswer.pending ?? [];
    assertEqual(pending.length, 1, 'one real pending approval');
    const approval = pending[0];
    evidence.approval = { id: approval.approval_id, tool: approval.tool ?? approval.call ?? null, taskId: approval.task_id ?? taskId, expiresAtMs: approval.expires_at_ms };
    assert(await page.locator('[data-lf-approval-allow]').isVisible(), 'allow button is actionable');
    assert(await page.locator('[data-lf-approval-deny]').isVisible(), 'deny button is actionable');
    const approvalCardText = await page.locator('[data-lf-approval]').innerText();
    assert(approvalCardText.includes('等待确认'), `approval card text: ${approvalCardText.slice(0, 160)}`);
    assert((await page.locator('[data-lf-ops]').innerText()).includes('terminal.write'), 'approval card names terminal.write in the sidebar');
    assert((await page.locator('[data-lf-ops-sub]').innerText()).includes('1 个等待确认'), 'sidebar task line names the one pending approval');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'real-approval-1600x896.png') });

    // Allowing is one POST; the real call completes and the observation stream shows its output.
    const approvalGetsBefore = countOf(requests, 'GET', '/api/local/approvals');
    const detailGetsBefore = countOf(requests, 'GET', `/api/local/tasks/${taskId}`);
    await page.locator('[data-lf-approval-allow]').click();
    await waitFor(async () => (await page.locator('[data-lf-approval]').count()) === 0, { label: 'approval leaves after allow' });
    const askResult = await ask;
    assertEqual(askResult.result?.isError, false, 'terminal.write result after allow');
    const askText = mcp.text(askResult);
    assert(askText.includes('written') || askText.includes('real-page-ok') || askText.includes('"ok"'), `terminal.write result: ${askText.slice(0, 160)}`);
    assertEqual(countOf(requests, 'POST', `/api/local/approvals/${approval.approval_id}/decision`), 1, 'one decision POST');
    assertEqual(countOf(requests, 'GET', '/api/local/approvals'), approvalGetsBefore, 'no approvals re-read after a successful decision');
    assertEqual(countOf(requests, 'GET', `/api/local/tasks/${taskId}`), detailGetsBefore, 'no task re-read after a successful decision');
    await waitFor(async () => (await page.locator('[data-lf-obs="terminal"]').innerText()).includes('real-page-ok'), { label: 'terminal observation shows the approved write' });
    await waitFor(async () => (await page.locator('[data-lf-ops]').innerText()).includes('已允许') || (await page.locator('[data-lf-approval-history]').count()) > 0, { label: 'approval history row after allow' });
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'real-approved-1600x896.png') });
    const approvalsAfter = await (await fetch(`${device.base}/api/local/approvals?task_id=${encodeURIComponent(taskId)}`)).json();
    assertEqual((approvalsAfter.pending ?? []).length, 0, 'no real pending approval after allow');
    assertEqual((approvalsAfter.recent ?? []).length >= 1, true, 'real approval history row');
    evidence.approval.after = { pending: (approvalsAfter.pending ?? []).length, recent: (approvalsAfter.recent ?? []).length };

    // Pause / resume against the real operator endpoint.
    await page.locator('[data-lf-pause]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('AI 已暂停'), { label: 'paused chip' });
    await waitFor(async () => (await (await fetch(`${device.base}/api/local/operator`)).json()).operator_paused === true, { label: 'real operator paused' });
    await page.locator('[data-lf-pause]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('AI 正在操作'), { label: 'resumed chip' });
    await waitFor(async () => (await (await fetch(`${device.base}/api/local/operator`)).json()).operator_paused === false, { label: 'real operator resumed' });
    assertEqual(await countOf(requests, 'POST', '/api/local/operator/pause'), 2, 'two real pause POSTs');

    // Takeover: real handover closes observation, the terminal becomes interactive, handback resumes.
    await page.locator('[data-lf-takeover]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('你已接手'), { label: 'real handed-over chip' });
    await waitFor(() => page.locator('[data-lf-handback]').isVisible(), { label: 'real handback button' });
    const readTaskState = async () => (await (await fetch(`${device.base}/api/local/tasks/${encodeURIComponent(taskId)}`)).json()).task?.state;
    assertEqual(await readTaskState(), 'handed_over', 'real task state handed_over');
    assertEqual(await countOf(requests, 'POST', `/api/local/operator/tasks/${taskId}/takeover`), 1, 'one takeover POST');
    assert((await page.locator('[data-lf-window="terminal"] [data-lf-interactive="terminal"]').count()) > 0, 'terminal becomes the operator interactive view');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'real-handed-over-1600x896.png') });
    await page.locator('[data-lf-handback]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('AI 正在操作'), { label: 'handback resumes AI' });
    await waitFor(() => countOf(requests, 'GET', '/api/local/observe') === 2, { label: 'observe reopens after handback' });
    assertEqual(await readTaskState(), 'running', 'real task state running after handback');

    // The interactive terminal the takeover mounted leaves its 15 s `terminal.read` long-poll on
    // the task's session; real `end` refuses while any call is in flight (409 calls_in_flight).
    // The page lists those page-plane reads as in-flight cards with 取消, so cancel them first.
    await page.waitForTimeout(400);
    const leftoverReads = await page.locator('[data-lf-cancel-call]').count();
    evidence.leftoverPageReads = leftoverReads;
    for (let i = 0; i < 8 && (await page.locator('[data-lf-cancel-call]').count()) > 0; i += 1) {
      await page.locator('[data-lf-cancel-call]').first().click();
      await page.waitForTimeout(350);
    }
    await waitFor(async () => (await page.locator('[data-lf-cancel-call]').count()) === 0, { label: 'in-flight page reads settled before end' });
    // Reconcile against the real operator snapshot: a card the page marked 已取消 can still be a
    // live read (or a read the page never listed). Cancel every trace the snapshot still names
    // through the operator cancel route (the same route the page uses), then wait for the
    // snapshot to drain; the operator's cancel-longpoll fix should end those reads promptly.
    const listInFlight = async () => {
      const snapshot = await (await fetch(`${device.base}/api/local/operator`)).json();
      return (snapshot.in_flight ?? []).filter((entry) => typeof entry.trace === 'string' || typeof entry.call === 'string');
    };
    const inFlightT0 = Date.now();
    const cancelLog = [];
    let snapshotCanceled = 0;
    const before = await listInFlight();
    for (const entry of before) {
      const trace = entry.trace ?? entry.call;
      if (cancelLog.some((one) => one.trace === trace)) continue;
      const answer = await fetch(`${device.base}/api/local/operator/calls/${encodeURIComponent(trace)}/cancel`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', origin: device.base, referer: `${device.base}/` },
        body: '{}'
      });
      const body = await answer.json().catch(() => null);
      if (body?.cancelled === true) snapshotCanceled += 1;
      cancelLog.push({ trace, tool: entry.tool ?? null, status: answer.status, cancelled: body?.cancelled ?? null });
    }
    let drainedMs = null;
    for (;;) {
      if ((await listInFlight()).length === 0) {
        drainedMs = Date.now() - inFlightT0;
        break;
      }
      if (Date.now() - inFlightT0 > 22000) break;
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
    evidence.inFlightDrainedMs = Date.now() - inFlightT0;
    evidence.operatorCancel = { snapshotBefore: before.length, canceled: snapshotCanceled, calls: cancelLog, drainedMs };
    assert(drainedMs !== null, 'real in-flight calls drained before end');

    // End: the real end dialog completes the task.
    await page.locator('[data-lf-end-task]').first().click();
    await waitFor(() => page.locator('[data-lf-end-dialog]').isVisible(), { label: 'real end dialog' });
    await page.locator('[data-lf-end-outcome="completed"]').click();
    await page.locator('[data-lf-end-reason]').fill('真机验收：构建与观察均通过');
    await page.locator('[data-lf-end-confirm]').click();
    await waitFor(async () => (await page.locator('[data-lf-end-dialog]').count()) === 0, { label: 'end dialog closes' });
    await waitFor(() => page.locator('[data-lf-ended-note]').isVisible(), { label: 'real ended note' });
    assertEqual(await readTaskState(), 'completed', 'real task state completed');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'real-ended-1600x896.png') });
    assert((await page.locator('body').innerText()).includes('任务已完成'), 'completed word on the real chrome');
    const endedDetail = await (await fetch(`${device.base}/api/local/tasks/${taskId}`)).json();
    assertEqual(endedDetail.task.state, 'completed', 'real task document completed');
    assert((endedDetail.calls ?? []).some((call) => call.tool === 'terminal.write' && call.state === 'completed'), 'real terminal.write call completed');

    // One /events stream, no polling, no cookies, no external requests.
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(500);
    const requestsAtEnd = requests.length;
    await page.waitForTimeout(1300);
    assertEqual(requests.length, requestsAtEnd, 'no requests while idle after the task ended');
    assertEqual(await countOf(requests, 'GET', '/events'), 1, 'exactly one /events stream');
    assertEqual(await countOf(requests, 'GET', '/api/local/tasks'), 1, 'task list read once; events update the rest');
    const detailGets = countOf(requests, 'GET', `/api/local/tasks/${taskId}`);
    // One read on selection plus at most one reconcile after a stale cancel card (`call_unknown`).
    assert(detailGets >= 1 && detailGets <= 2, `task detail read once on selection, at most one reconcile: got ${detailGets}`);
    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    const unexpectedConsole = consoleErrors.filter((entry) => !/favicon|404|409/i.test(entry));
    assertEqual(unexpectedConsole.length, 0, `no console errors: ${unexpectedConsole.slice(0, 5).join(' | ')}`);
    evidence.local = {
      taskId, terminalSession: termId,
      requests: requests.length,
      counts: {
        events: countOf(requests, 'GET', '/events'),
        observe: countOf(requests, 'GET', '/api/local/observe'),
        taskList: countOf(requests, 'GET', '/api/local/tasks'),
        taskDetail: countOf(requests, 'GET', `/api/local/tasks/${taskId}`),
        pause: countOf(requests, 'POST', '/api/local/operator/pause'),
        takeover: countOf(requests, 'POST', `/api/local/operator/tasks/${taskId}/takeover`),
        handback: countOf(requests, 'POST', `/api/local/operator/tasks/${taskId}/handback`),
        end: countOf(requests, 'POST', `/api/local/operator/tasks/${taskId}/end`),
        groupFleet: countOf(requests, 'GET', '/api/group/fleet')
      },
      consoleErrors, external
    };
    return { evidence, mcp };
  } catch (error) {
    console.error('REAL LOCAL DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1400).replace(/\n/g, ' | '));
    console.error('REAL LOCAL DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('REAL LOCAL DEBUG reqs:', requests.slice(-30).map((r) => `${r.method} ${r.path}`).join(' | '));
    console.error('REAL LOCAL DEBUG audit:', device.auditRows().slice(-6).map((r) => r.event ?? r.kind ?? '?').join(', '));
    console.error('REAL LOCAL DEBUG endError:', await page.locator('[data-lf-end-error]').innerText().catch(() => '(none)'));
    console.error('REAL LOCAL DEBUG operator:', await (await fetch(`${device.base}/api/local/operator`)).text().then((t) => t.slice(0, 700)).catch(() => '(unreadable)'));
    console.error('REAL LOCAL DEBUG responses:', responses.slice(-10).map((entry) => `${entry.method} ${entry.path} ${entry.status} ${entry.body.slice(0, 160)}`).join(' || '));
    await page.screenshot({ path: '/tmp/gate-real-local-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await context.close();
  }
}

// ── Leg `access`: real clients/profile, policy CAS + conflict, audit rows ───────────────────
async function openAccess(page) {
  // A page with no task opens Access from its empty-state entry; a page with a task uses the
  // avatar menu. Both reach the same D Access sheet.
  if (await page.locator('[data-lf-view-access]').isVisible().catch(() => false)) {
    await page.locator('[data-lf-view-access]').click();
  } else {
    await page.locator('[data-lf-avatar]').click();
    await waitFor(() => page.locator('[data-lf-open-mcp]').isVisible(), { label: 'avatar menu open-mcp' });
    await page.locator('[data-lf-open-mcp]').click();
  }
  await waitFor(() => page.locator('[data-lf-access]').isVisible(), { label: 'real Access sheet' });
  await waitFor(() => page.locator('[data-lf-client-row="install"]').isVisible(), { label: 'real install client row' });
  await waitFor(() => page.locator('[data-lf-policy-editor]').isVisible(), { label: 'real policy editor' });
}

async function runAccessLeg(browser, device, evidenceDir) {
  const { context, page, requests, consoleErrors, external } = await openPage(browser, device.base);
  const evidence = {};
  const readClients = async () => (await fetch(`${device.base}/api/local/clients`)).json();
  const readPolicy = async () => (await fetch(`${device.base}/api/local/approvals/policy`)).json();
  const postPolicy = async (body) => {
    // The real runtime accepts the write only from the machine's own page origin.
    const response = await fetch(`${device.base}/api/local/approvals/policy`, { method: 'POST', headers: { 'content-type': 'application/json', origin: device.base, referer: `${device.base}/` }, body: JSON.stringify(body) });
    return { status: response.status, value: await response.json() };
  };
  try {
    await page.goto(device.base + '/', { waitUntil: 'domcontentloaded' });
    // A new browser context always starts at the onboarding card (its state lives in the page's
    // local storage), even on a device that was already used.
    await page.locator('[data-lf-onboarding]').waitFor({ state: 'visible', timeout: 10000 });
    await page.waitForTimeout(300);
    await page.getByRole('button', { name: /仅使用本机/ }).click();
    await waitFor(() => page.evaluate(() => document.querySelector('[data-lf-shell]')?.getAttribute('data-onboarding') === 'false'), { label: 'onboarded shell in access leg' });
    await waitFor(() => page.evaluate(() => document.querySelector('[data-lf-view-access]') !== null || window.location.hash.includes('/machine/')), { label: 'local shell route settled' });
    await page.waitForTimeout(500);
    await openAccess(page);

    // 1) Real clients + profile tables from GET /api/local/clients.
    const clientsDoc = await readClients();
    const install = clientsDoc.clients.find((entry) => entry.client_key === 'install');
    assert(install !== undefined, 'real clients lists the install credential');
    const coreCount = clientsDoc.profiles.core.tools.length;
    const fullCount = clientsDoc.profiles.full.tools.length;
    assert(![...clientsDoc.profiles.core.tools, ...clientsDoc.profiles.full.tools].some((tool) => String(tool).startsWith("txn.")), 'real profile tables never list txn.*');
    evidence.clients = { coreTools: coreCount, fullTools: fullCount, initialProfile: install.tools_profile };
    const accessText = await page.locator('[data-lf-access]').innerText();
    for (const needle of ['接入与策略', '接入端点', 'AI 客户端', '确认策略', '等待确认与历史', '核心 core', '完整 full']) assert(accessText.includes(needle), `Access text ${JSON.stringify(needle)}`);
    assert(accessText.includes('本机 AI'), 'real install client label 本机 AI');
    assert(accessText.includes('terminal.write') && accessText.includes('forward.add'), 'profile tables list real core/full tools');
    assert(!accessText.includes('txn.begin') && !accessText.includes('txn.update'), 'txn.* tools never shown on Access');
    assertEqual(await countOf(requests, 'GET', '/api/local/clients'), 1, 'one clients read on open');
    assertEqual(await countOf(requests, 'GET', '/api/local/approvals/policy'), 1, 'one policy read on open');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'real-access-1600x896.png') });

    // 2) Profile switch install core -> full: real POST, file persisted, audit row, MCP tools grow.
    const coreMcp = new McpClient(device.base);
    await coreMcp.initialize({ name: 'profile-counter', version: '0.1' });
    const coreTools = (await coreMcp.tools()).length;
    await page.locator('[data-lf-client-profile-btn="install:full"]').click();
    await waitFor(() => page.locator('[data-lf-profile-notice]').isVisible(), { label: 'profile notice' });
    await waitFor(async () => (await readClients()).clients.find((entry) => entry.client_key === 'install')?.tools_profile === 'full', { label: 'real profile stored as full' });
    assert((await page.locator('[data-lf-profile-notice]').innerText()).includes('完整 full'), 'profile notice names full');
    const fullMcp = new McpClient(device.base);
    await fullMcp.initialize({ name: 'profile-counter', version: '0.1' });
    const fullTools = (await fullMcp.tools()).length;
    evidence.profile = { coreTools, fullTools, switchPosts: countOf(requests, 'POST', '/api/local/clients/profile'), audit: device.auditRows().filter((row) => row.event === 'profile.updated').length };
    assertEqual(countOf(requests, 'POST', '/api/local/clients/profile'), 1, 'one profile switch POST');
    assert(fullTools > coreTools, `full profile advertises more tools (${coreTools} -> ${fullTools})`);
    assertEqual(device.auditRows().filter((row) => row.event === 'profile.updated').length, 1, 'one profile.updated audit row');
    assertEqual(device.auditRows().find((row) => row.event === 'profile.updated')?.tools_profile, 'full', 'audit row records the new profile');

    // Reload: the real device persisted the profile and the page reads it back.
    await page.reload({ waitUntil: 'domcontentloaded' });
    await waitFor(() => page.evaluate(() => document.querySelector('[data-lf-shell]')?.getAttribute('data-onboarding') === 'false'), { label: 'reloaded shell' });
    await openAccess(page);
    await waitFor(async () => (await page.locator('[data-lf-client-row="install"]').getAttribute('data-lf-client-profile')) === 'full', { label: 'profile persisted across a reload' });
    evidence.profile.persistedAfterReload = true;

    // 3) Policy CAS: default ask tools + browser actions, then a real 409 conflict and reload.
    const initialPolicy = await readPolicy();
    const baseRevision = initialPolicy.revision;
    await waitFor(async () => (await page.locator('[data-lf-policy-revision]').innerText()).includes(`修订 ${baseRevision}`), { label: `policy revision ${baseRevision}` });
    await page.uncheck('[data-lf-policy-tool="runs.exec"] input');
    await page.check('[data-lf-policy-browser="ask"] input');
    await page.locator('[data-lf-policy-save]').click();
    await waitFor(async () => (await readPolicy()).revision === baseRevision + 1, { label: 'real policy revision 1 saved' });
    await waitFor(async () => (await page.locator('[data-lf-policy-notice]').innerText()).includes(`修订 ${baseRevision + 1}`), { label: 'policy save notice' });
    const savedPolicy = await readPolicy();
    assertEqual(savedPolicy.default.browser_actions, 'ask', 'real default browser action saved as ask');
    assertEqual(JSON.stringify([...savedPolicy.default.ask_tools].sort()), JSON.stringify(['terminal.write', 'files.write', 'files.mkdir', 'host.restart'].sort()), 'runs.exec removed from the real ask list');
    assertEqual(device.auditRows().filter((row) => row.event === 'approval.policy.updated').length, 1, 'one approval.policy.updated audit row');

    // Another tab (direct API) writes revision +2 while the page still holds +1: the page's save must 409.
    const externalWrite = await postPolicy({ expected_revision: baseRevision + 1, ask_tools: ['terminal.write', 'runs.exec', 'files.write', 'files.mkdir', 'host.restart'], browser_actions: 'allow' });
    assertEqual(externalWrite.status, 200, 'external policy write succeeded');
    assertEqual(externalWrite.value.revision, baseRevision + 2, 'external policy write revision');
    // Make the draft dirty (the save button is disabled while the draft equals the saved policy),
    // then save from the stale revision: the real runtime answers 409 policy_conflict.
    await page.uncheck('[data-lf-policy-tool="files.mkdir"] input');
    await page.locator('[data-lf-policy-save]').click();
    await waitFor(() => page.locator('[data-lf-policy-conflict]').isVisible(), { label: 'real policy conflict banner' });
    const conflictText = await page.locator('[data-lf-policy-conflict]').innerText();
    assert(conflictText.includes('策略冲突'), `conflict banner: ${conflictText}`);
    assert(conflictText.includes(String(baseRevision + 2)), `conflict names the server revision: ${conflictText}`);
    assertEqual(await page.locator('[data-lf-policy-tool="files.mkdir"] input').isChecked(), false, 'draft kept across the real 409');
    assertEqual(await page.locator('[data-lf-policy-tool="host.restart"] input').isChecked(), true, 'draft keeps the other checks across the real 409');
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'real-policy-conflict-1600x896.png') });
    await page.locator('[data-lf-policy-conflict] [data-lf-policy-reload]').click();
    await waitFor(async () => (await page.locator('[data-lf-policy-conflict]').count()) === 0, { label: 'conflict cleared after reload' });
    await waitFor(async () => (await page.locator('[data-lf-policy-revision]').innerText()).includes(`修订 ${baseRevision + 2}`), { label: 'reloaded real revision +2' });
    assertEqual(await page.locator('[data-lf-policy-tool="files.mkdir"] input').isChecked(), true, 'reload replaces the draft with the server policy');
    assertEqual(await page.locator('[data-lf-policy-browser="allow"] input').isChecked(), true, 'reload shows the server browser action');

    // Edit again from the reloaded revision and save.
    await page.uncheck('[data-lf-policy-tool="runs.exec"] input');
    await page.check('[data-lf-policy-browser="ask"] input');
    await page.locator('[data-lf-policy-save]').click();
    await waitFor(async () => (await readPolicy()).revision === baseRevision + 3, { label: 'real policy revision +3 saved' });
    await waitFor(async () => (await page.locator('[data-lf-policy-notice]').innerText()).includes(`修订 ${baseRevision + 3}`), { label: 'final save notice' });
    const finalPolicy = await readPolicy();
    assertEqual(finalPolicy.default.browser_actions, 'ask', 'final real browser action ask');
    assertEqual(JSON.stringify([...finalPolicy.default.ask_tools].sort()), JSON.stringify(['terminal.write', 'files.write', 'files.mkdir', 'host.restart'].sort()), 'final real ask list');
    evidence.policy = { baseRevision, finalRevision: finalPolicy.revision, saves: countOf(requests, 'POST', '/api/local/approvals/policy'), audit: device.auditRows().filter((row) => row.event === 'approval.policy.updated').length };
    assertEqual(countOf(requests, 'POST', '/api/local/approvals/policy'), 3, 'three policy POSTs: default, conflicting, reloaded');
    assertEqual(device.auditRows().filter((row) => row.event === 'approval.policy.updated').length, 3, 'three approval.policy.updated audit rows');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'real-policy-1600x896.png') });

    // 4) Idle: no polling, no external requests, no unexpected console errors.
    const requestsAtEnd = requests.length;
    await page.waitForTimeout(1300);
    assertEqual(requests.length, requestsAtEnd, 'no requests while idle on Access');
    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    assertEqual(consoleErrors.filter((entry) => !/409/.test(entry)).length, 0, `console errors beyond the expected 409: ${consoleErrors.slice(0, 5).join(' | ')}`);
    assertEqual(await countOf(requests, 'GET', '/events'), 2, 'one /events stream per page load (initial + the persistence reload)');
    evidence.requests = requests.length;
    evidence.consoleErrors = consoleErrors;
    return evidence;
  } catch (error) {
    console.error('REAL ACCESS DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1400).replace(/\n/g, ' | '));
    console.error('REAL ACCESS DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('REAL ACCESS DEBUG reqs:', requests.slice(-25).map((r) => `${r.method} ${r.path}`).join(' | '));
    console.error('REAL ACCESS DEBUG audit:', device.auditRows().slice(-8).map((r) => `${r.event ?? r.kind ?? '?'}`).join(', '));
    await page.screenshot({ path: '/tmp/gate-real-access-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await context.close();
  }
}

// ── C1: the page's own MCP door (media/raw answers through a page transaction) ────────────────
async function runC1Leg(browser, device, evidenceDir) {
  const opened = await openPage(browser, device.base);
  const { context, page, requests, consoleErrors, external } = opened;
  const evidence = {};
  const workspace = path.join(device.data, 'workspace');
  mkdirSync(workspace, { recursive: true });
  // A text file well over 64 KiB: a 64 KiB window or a shaped/MCP-block answer would lose its tail.
  const bigContent =
    'C1-HEAD-MARKER\n' +
    Array.from({ length: 1800 }, (_, index) => `line ${String(index).padStart(5, '0')} ${'x'.repeat(60)}`).join('\n') +
    '\nC1-TAIL-MARKER\n';
  const bigBytes = Buffer.byteLength(bigContent, 'utf8');
  assert(bigBytes > 65536, `C1 big file must exceed 64 KiB: ${bigBytes}`);
  writeFileSync(path.join(workspace, 'c1-big.txt'), bigContent, 'utf8');
  const server = createServer((_req, res) => {
    res.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
    res.end('<!doctype html><html><head><title>C1 Browser Shot</title></head><body style="margin:0;background:#fff;font:28px sans-serif"><h1 style="color:#121214">C1-BROWSER-OK</h1><p>real page screenshot</p></body></html>');
  });
  try {
    await page.goto(device.base + '/', { waitUntil: 'domcontentloaded' });
    await waitFor(() => page.locator('[data-lf-onboarding]').isVisible(), { label: 'C1 onboarding card' });
    await page.getByRole('button', { name: /仅使用本机/ }).click();
    await waitFor(() => page.evaluate(() => document.querySelector('[data-lf-shell]')?.getAttribute('data-onboarding') === 'false'), { label: 'C1 onboarding done' });
    await waitFor(() => page.evaluate(() => document.querySelector('[data-lf-shell]')?.getAttribute('data-group-state') === 'local'), { label: 'C1 local shell' });

    // ── Files: read a >64 KiB file in full through the page transaction, then save it back ─────
    await page.locator('[data-lf-window-tab="files"]').click();
    const files = page.locator('[data-lf-embedded="files"]');
    await waitFor(() => files.isVisible(), { label: 'real Files page mount' });
    await waitFor(async () => (await files.innerText()).includes('c1-big.txt'), { label: 'real Files list shows c1-big.txt', timeout: 15000 });
    await files.locator('button.files-name', { hasText: 'c1-big.txt' }).first().click();
    await waitFor(() => page.locator('#files-editor').isVisible(), { label: 'real Files editor opens', timeout: 15000 });
    await waitFor(async () => (await page.locator('#files-editor').inputValue()).length === bigContent.length, { label: 'real Files reads the >64 KiB file in full', timeout: 15000 });
    const readText = await page.locator('#files-editor').inputValue();
    assert(readText === bigContent, `editor holds the whole file: got ${readText.length}/${bigContent.length} chars`);
    assert(!(await files.innerText()).includes('could not be opened'), 'no file-open error sentence on the Files page');
    evidence.files = { bytes: bigBytes, editorChars: readText.length, readComplete: true, pageMcpPosts: countOf(requests, 'POST', '/api/local/mcp') };

    const edited = bigContent.replace('C1-TAIL-MARKER', 'C1-SAVED-MARKER') + 'C1-APPENDED-BY-PAGE\n';
    await page.locator('#files-editor').fill(edited);
    await waitFor(async () => files.getByRole('button', { name: 'Save', exact: true }).isEnabled(), { label: 'Files Save enabled after edit' });
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'real-c1-files-1600x896.png') });
    await files.getByRole('button', { name: 'Save', exact: true }).click();
    await waitFor(async () => (await files.innerText()).includes('Saved /c1-big.txt'), { label: 'real Files saved note', timeout: 15000 });
    await waitFor(() => readFileSync(path.join(workspace, 'c1-big.txt'), 'utf8') === edited, { label: 'saved file equals the edited >64 KiB text', timeout: 8000 });
    const saved = readFileSync(path.join(workspace, 'c1-big.txt'), 'utf8');
    assertEqual(saved.length, Buffer.byteLength(edited, 'utf8'), 'saved byte length equals the full edited text');
    assert(saved.startsWith('C1-HEAD-MARKER\n') && saved.includes('C1-SAVED-MARKER') && saved.endsWith('C1-APPENDED-BY-PAGE\n'), 'saved file keeps head, tail and appended marker');
    evidence.files.savedChars = saved.length;
    evidence.files.savedComplete = true;
    evidence.files.pageMcpPostsAfterSave = countOf(requests, 'POST', '/api/local/mcp');

    // ── Browser: takeover, open a real local page in the interactive BrowserPane, screenshot ───
    const mcp = new McpClient(device.base);
    await mcp.initialize();
    const begin = await mcp.call('task.begin', { key: 'c1-page', title: 'C1 真机媒体验证', plan: ['打开本地页面并截图'] });
    const taskId = JSON.parse(mcp.text(begin)).task_id;
    evidence.taskId = taskId;
    await waitFor(async () => (await page.locator('[data-lf-task-chip]').innerText()).includes('C1 真机媒体验证'), { label: 'C1 real task selected' });
    // Takeover needs an open session to hand over; a pty session gives the real handover something
    // to attach, and the observation window mounts alongside the interactive Browser pane.
    const term = await mcp.call('terminal.create', { kind: 'pty', cols: 100, rows: 24, goal: 'C1 page' }, { meta: metaOf(taskId, 0) });
    evidence.terminal = JSON.parse(mcp.text(term)).id;
    await waitFor(async () => (await (await fetch(`${device.base}/api/local/tasks/${encodeURIComponent(taskId)}`)).json()).calls?.some((call) => call.tool === 'terminal.create' && call.state === 'completed'), { label: 'C1 terminal session opened' });
    await page.waitForTimeout(500);
    await page.locator('[data-lf-takeover]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('你已接手'), { label: 'C1 takeover 你已接手' });
    await page.locator('[data-lf-window-tab="browser"]').click();
    const pane = page.locator('[data-lf-interactive="browser"]');
    await waitFor(() => pane.isVisible(), { label: 'interactive Browser pane mounted after takeover' });
    await waitFor(() => pane.locator('#browser-address').isVisible(), { label: 'real BrowserPane address field' });
    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const browserPort = server.address().port;
    const browserUrl = `http://127.0.0.1:${browserPort}/`;
    const mcpBeforeBrowser = countOf(requests, 'POST', '/api/local/mcp');
    await pane.locator('#browser-address').fill(browserUrl);
    await pane.getByRole('button', { name: 'Open new tab', exact: true }).click();
    await waitFor(() => pane.locator('img.browser-shot').isVisible(), { label: 'real browser screenshot image', timeout: 30000 });
    await waitFor(async () => pane.locator('img.browser-shot').evaluate((img) => img.complete && img.naturalWidth > 0), { label: 'real browser screenshot decoded', timeout: 15000 });
    const shot = await pane.locator('img.browser-shot').evaluate((img) => ({ srcPrefix: img.src.slice(0, 22), srcChars: img.src.length, width: img.naturalWidth, height: img.naturalHeight }));
    assert(shot.srcPrefix.startsWith('data:image/png;base64,'), `browser screenshot is a data URL: ${shot.srcPrefix}`);
    assert(shot.width > 0 && shot.height > 0, `browser screenshot decoded: ${shot.width}x${shot.height}`);
    const paneText = await pane.innerText();
    assert(!/Open failed|could not be taken|Navigate failed/.test(paneText), `no browser action error: ${paneText.slice(0, 200)}`);
    evidence.browser = { url: browserUrl, shot, pageMcpPosts: countOf(requests, 'POST', '/api/local/mcp') - mcpBeforeBrowser };

    // Refresh view asks for another real screenshot through the same page door.
    const beforeRefresh = countOf(requests, 'POST', '/api/local/mcp');
    await pane.getByRole('button', { name: 'Refresh view', exact: true }).click();
    await waitFor(async () => countOf(requests, 'POST', '/api/local/mcp') > beforeRefresh, { label: 'Refresh view posts another page txn', timeout: 10000 });
    await page.waitForTimeout(900);
    await waitFor(async () => pane.locator('img.browser-shot').evaluate((img) => img.complete && img.naturalWidth > 0), { label: 'refreshed browser screenshot decoded', timeout: 15000 });
    evidence.browser.refreshPosts = countOf(requests, 'POST', '/api/local/mcp') - beforeRefresh;
    evidence.browser.refreshOk = true;
    // Keep the captured remote page in frame for the evidence screenshot.
    await pane.locator('img.browser-shot').scrollIntoViewIfNeeded();
    await page.waitForTimeout(300);
    await page.screenshot({ path: path.join(evidenceDir, 'real-c1-browser-1600x896.png') });

    // ── Screen: the real Screen page; on a host with no signed-in desktop helper it must state
    // that honestly and disable the capture (a capture cannot succeed without a display).
    await page.locator('[data-lf-rail-btn="more"]').click();
    await waitFor(() => page.locator('[data-lf-more-menu]').isVisible(), { label: 'more menu open' });
    await page.locator('[data-lf-more-window="screen"]').click();
    const screen = page.locator('[data-lf-embedded="screen"]');
    await waitFor(() => screen.isVisible(), { label: 'real Screen page mount' });
    await waitFor(async () => (await screen.locator('button.screen-capture').count()) > 0, { label: 'Screen capture control present' });
    await page.waitForTimeout(300);
    const screenTextBefore = await screen.innerText();
    const screenDisabled = await screen.locator('button.screen-capture').isDisabled();
    const screenEvidence = { enabled: !screenDisabled, captured: false, note: screenTextBefore.replace(/\s+/g, ' ').slice(0, 300) };
    if (!screenDisabled) {
      await screen.locator('button.screen-capture').click();
      await page.waitForTimeout(2500);
      screenEvidence.captured = (await screen.locator('img.screen-shot').count()) > 0;
      screenEvidence.note = (await screen.innerText()).replace(/\s+/g, ' ').slice(0, 300);
      assert(screenEvidence.captured || /capture|helper|refus|failed|off/i.test(screenEvidence.note), `Screen page explains its capture state: ${screenEvidence.note}`);
    } else {
      assert(/Capture is off|helper/i.test(screenTextBefore), `Screen page states the helper reason when capture is disabled: ${screenTextBefore.slice(0, 200)}`);
    }
    evidence.screen = screenEvidence;
    evidence.pageMcpPosts = countOf(requests, 'POST', '/api/local/mcp');
    evidence.external = external;
    evidence.consoleErrors = consoleErrors.filter((entry) => !/favicon|404/i.test(entry));
    await page.screenshot({ path: path.join(evidenceDir, 'real-c1-screen-1600x896.png') });
    return evidence;
  } catch (error) {
    console.error('REAL C1 DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1600).replace(/\n/g, ' | '));
    console.error('REAL C1 DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('REAL C1 DEBUG reqs:', requests.slice(-30).map((r) => `${r.method} ${r.path}`).join(' | '));
    console.error('REAL C1 DEBUG responses:', (opened.responses ?? []).slice(-10).map((entry) => `${entry.method} ${entry.path} ${entry.status} ${String(entry.body ?? '').slice(0, 150)}`).join(' || '));
    console.error('REAL C1 DEBUG device log:', readFileSync(device.logPath, 'utf8').split('\n').slice(-12).join(' | '));
    await page.screenshot({ path: '/tmp/gate-real-c1-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await new Promise((resolve) => server.close(() => resolve()));
    await context.close();
  }
}

// ── CLI ───────────────────────────────────────────────────────────────────────────────────────
function parseArgs(argv) {
  const args = { only: null, evidence: null, deviceBin: process.env.SUMMRISE_DEVICE_BIN ?? null, keep: false, help: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') args.help = true;
    else if (arg === '--keep') args.keep = true;
    else if (arg === '--only') args.only = (argv[++i] ?? '').split(',').map((s) => s.trim()).filter(Boolean);
    else if (arg === '--evidence') args.evidence = argv[++i] ?? null;
    else if (arg === '--device-bin') args.deviceBin = argv[++i] ?? null;
    else throw new Error(`unknown argument ${arg}`);
  }
  return args;
}
const LEGS = ['local', 'access', 'c1'];
async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`usage: node scripts/gate-real.mjs --device-bin PATH [--only ${LEGS.join(',')}] [--evidence DIR] [--keep]`);
    return;
  }
  const binary = args.deviceBin === null ? null : path.resolve(args.deviceBin);
  assert(binary !== null && existsSync(binary), 'pass --device-bin PATH (or SUMMRISE_DEVICE_BIN) naming a built summrise-device');
  const only = args.only === null ? LEGS : args.only;
  for (const leg of only) assert(LEGS.includes(leg), `unknown leg ${leg} (known: ${LEGS.join(',')})`);
  const evidenceDir = args.evidence ? path.resolve(args.evidence) : DEFAULT_EVIDENCE;
  mkdirSync(evidenceDir, { recursive: true });
  assert(existsSync(DIST_INDEX), `built page not found at ${DIST_INDEX}; run npm run build first`);
  const workRoot = mkdtempSync(path.join(os.tmpdir(), 'summrise-gate-real-'));
  const report = { startedAt: new Date().toISOString(), deviceBin: binary, deviceBinSha256: createHash('sha256').update(readFileSync(binary)).digest('hex'), pageDistSha256: createHash('sha256').update(readFileSync(DIST_INDEX)).digest('hex'), legs: {}, passed: [], failed: [] };
  const chrome = chromeForDevice();
  report.chrome = chrome;
  let device = null;
  let browser = null;
  try {
    device = await bootDevice(binary, workRoot, chrome === null ? {} : { SUMMRISE_CHROME: chrome, SUMMRISE_CHROME_NO_SANDBOX: '1' });
    report.device = { base: device.base.replace(/:\d+$/, ':PORT'), port: device.port, data: device.data };
    browser = await chromium.launch({ executablePath: findChromium(), args: ['--no-sandbox'] });
    let mcp = null;
    for (const leg of only) {
      const t0 = Date.now();
      try {
        let evidence;
        if (leg === 'local') {
          const result = await runLocalLeg(browser, device, evidenceDir);
          evidence = result.evidence;
          mcp = result.mcp;
        } else if (leg === 'access') {
          evidence = await runAccessLeg(browser, device, evidenceDir);
        } else {
          evidence = await runC1Leg(browser, device, evidenceDir);
        }
        report.legs[leg] = { ok: true, ms: Date.now() - t0, evidence };
        report.passed.push(leg);
        console.log(`PASS ${leg} (${Date.now() - t0}ms)`);
      } catch (error) {
        report.legs[leg] = { ok: false, ms: Date.now() - t0, error: String(error?.stack ?? error).slice(0, 2500) };
        report.failed.push(leg);
        console.error(`FAIL ${leg}: ${error?.message ?? error}`);
      }
    }
    void mcp;
    try {
      writeFileSync(path.join(evidenceDir, 'real-device.log'), readFileSync(device.logPath));
      writeFileSync(path.join(evidenceDir, 'real-audit-events.jsonl'), readFileSync(device.auditPath));
    } catch { /* best effort */ }
  } finally {
    if (browser !== null) await browser.close().catch(() => {});
    if (device !== null) await device.close();
    writeFileSync(path.join(evidenceDir, 'real-gate-report.json'), JSON.stringify(report, null, 2));
    if (args.keep) console.error(`gate-real: kept device work dir ${workRoot}`);
    else rmSync(workRoot, { recursive: true, force: true });
  }
  console.log(`gate-real: ${report.passed.join(', ') || 'none'} passed; ${report.failed.join(', ') || 'none'} failed; evidence=${evidenceDir}`);
  if (report.failed.length > 0) process.exit(1);
}
main().catch((error) => { console.error(`gate-real: ${error?.stack ?? error}`); process.exit(1); });
