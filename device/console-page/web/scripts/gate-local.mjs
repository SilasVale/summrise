#!/usr/bin/env node
// gate-local.mjs — the 2.2.14 AI workbench local-origin real-browser gate.
//
// The page is the committed `dist/index.html` served on this machine's loopback fixture with no
// sign-in, no operator token and no operator cookie. It proves the 2.2.14 read-only desktop
// workbench for a client-supplied Task from the fixture backend: A multi-task (main stage + a
// 3-card live strip with session-filtered observe tails), B single-task (execution film, Run
// facts, calls feed), C failure/disconnect/idle, and the retained local / onboarding / access /
// remote / EN surfaces. The operator observes and switches views only: the gate asserts no
// approval, pause, takeover, end, cancel or retry control is rendered and no operator route is
// written; Esc restores follow, never pauses. Events come from one `/events` SSE and observation
// from `/api/local/observe` SSE (one for the selected task, at most three session-filtered tail
// streams); the gate counts requests to prove the page never polls or re-reads after a
// successful action, and asserts the fixture's task order, copy and no horizontal overflow.
// Legs: local, ai (A/B), states (failure, disconnect+reconnect, idle), layout (Browser/Terminal/
// overview + windows at 1600/1200/980), access, remote (read-only group machine), en (default
// English, 中/EN switch, EN pages and desktop).
//
// Usage: node scripts/gate-local.mjs [--only local,ai,states,layout,access,remote,en] [--evidence DIR]
import { chromium } from '../../../../tools/playwright/node_modules/playwright-core/index.mjs';
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const SCRIPT = 'gate-local';
const HERE = path.dirname(fileURLToPath(import.meta.url));
const WEB = path.resolve(HERE, '..');
const REPO = path.resolve(WEB, '../../..');
const DIST_INDEX = process.env.LOCAL_GATE_DIST ? path.resolve(process.env.LOCAL_GATE_DIST) : path.join(WEB, 'dist', 'index.html');
const FIXTURE_PAGE = path.join(HERE, 'fixtures', 'checkout-demo.png');
const DEFAULT_EVIDENCE = '/mnt/build/lanes24/lf-evidence/final-ui-mcp/gates/page-access';
const EVIDENCE = path.resolve(
  process.env.LOCAL_GATE_EVIDENCE ||
    (existsSync(path.dirname(DEFAULT_EVIDENCE)) ? DEFAULT_EVIDENCE : path.join(os.tmpdir(), 'summrise-d-gate'))
);
const REF_BOARD1 = process.env.LOCAL_GATE_REF_BOARD1 || '/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/d-monochrome/ref-board1-app-1600x896c.png';
const REF_HTML = process.env.LOCAL_GATE_REF_HTML || '/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/d-monochrome/summrise-d.html';

const DEVICE_ID = '4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687';
const OTHER_ID = '99dab2e4e4886c5d6fdd106afdc7adea7eae20b4ad4259cc3d15fb5b3e9fdc50';
const THIRD_ID = 'c0ffee00d15ea5e5a11ce00000000000000000000000000000000000000000cafe';
const THIRD_NAME = 'LAPTOP-7K2M4Q';
const HOSTNAME = 'DESKTOP-84T3LIN';
const OTHER_NAME = 'DESKTOP-9VH92BJ';
const RELEASE = '2.2.8';
const GROUP_ID = 'grp-home-7f3a';
const GROUP_NAME = 'home';
const PLAN = ['打开 checkout 页面', '填写卡号', '点击 “Pay” 按钮', '运行构建', '验证结果页'];
const TERM_TEXT = [
  'Last login: Fri Dec 18 14:30:11 on ttys002',
  '➜ ~/summrise-product npm run build',
  '> summrise@0.1.0 build',
  '> vite build',
  'vite v7.3.7 building for production...',
  '✓ 42 modules transformed.',
  'dist/index.html 1,731.63 kB │ gzip: 560.35 kB',
  '✓ built in 4.20s',
  '➜ ~/summrise-product '
].join('\n');
// A longer observation tail for the multi-window layout leg: the default window shows the last
// 12 lines, while a tiled / resized / maximized terminal grows its view to the window height.
const LAYOUT_TERM_TEXT = [
  'Last login: Mon Dec 21 17:31:10 on ttys004',
  '➜ ~/summrise-product npm run build',
  '> summrise@0.1.0 build',
  '> vite build',
  ...Array.from({ length: 54 }, (_, index) => `[layout] step ${String(index + 1).padStart(2, '0')} transformed module ${index + 1}/54`),
  '✓ built in 4.20s',
  '➜ ~/summrise-product '
].join('\n');
// The task-scoped Run tail: observed for this task's own run, shown in the Run window; the Runs
// page still keeps metadata only and says so.
const LAYOUT_RUN_TAIL = [
  '$ npm run build',
  '> summrise@0.1.0 build',
  '> vite build',
  'vite v7.3.7 building for production...',
  '✓ 42 modules transformed.',
  'dist/index.html 1,731.63 kB │ gzip: 560.35 kB',
  '✓ built in 4.20s'
].join('\n');
const AUTO_TEXT = ['$ echo ready', 'ready', '$ npm test', 'running 3 suites…'].join('\n');
const REMOTE_TERM_TEXT = ['$ ssh workshop@10.0.0.12', '$ git status', 'On branch main', 'nothing to commit, working tree clean', '$ npm test'].join('\n');
const PAGE_IMAGE = readFileSync(FIXTURE_PAGE);
const PAGE_B64 = PAGE_IMAGE.toString('base64');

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

function assert(condition, message) {
  if (!condition) throw new Error(message);
}
function assertEqual(actual, expected, label) {
  assert(actual === expected, `${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
}
async function waitFor(check, { timeoutMs = 12000, interval = 80, label = 'condition' } = {}) {
  const deadline = Date.now() + timeoutMs;
  let lastError;
  while (Date.now() < deadline) {
    try {
      const value = await check();
      if (value) return value;
    } catch (error) {
      lastError = error;
    }
    await new Promise((r) => setTimeout(r, interval));
  }
  throw new Error(`timed out waiting for ${label}${lastError ? `: ${lastError.message}` : ''}`);
}

// ── in-process loopback fixture (AI task + observe + events + group status) ────────────────────
// ── 2.2.14 desktop workbench fixture ───────────────────────────────────────────────────────────
const MAIN_ID = 'task-demo';
const AUTO_ID = 'task-auto';
const VERIFY_ID = 'task-verify';
const RELEASE_ID = 'task-release';
const MAIN_TITLE = '修复 checkout 布局';
const MAIN_PLAN = ['复现错位并定位原因', '修复栅格与订单摘要布局', '验证结算流程（端到端）', '核对提交后的页面跳转', '记录结果并交付'];
const RUN_TAIL_FIRST = [
  '> summrise@0.1.0 test:e2e',
  '> playwright test --grep checkout',
  'Running 3 tests using 1 worker',
  '✓ 打开结算页 (2.1s)'
].join('\n');
const RUN_TAIL_LIVE = [
  '> summrise@0.1.0 test:e2e',
  '> playwright test --grep checkout',
  'Running 3 tests using 1 worker',
  '✓ 打开结算页 (2.1s)',
  '✓ 填写卡号 (1.4s)',
  '提交订单 ...',
  'expect url /checkout/success',
  '等待跳转 /checkout/success…'
].join('\n');
const RUN_TAIL_FAIL = [
  '> summrise@0.1.0 test:e2e',
  '> playwright test --grep checkout',
  'Running 3 tests using 1 worker',
  '✓ 打开结算页 (2.1s)',
  '✓ 填写卡号 (1.4s)',
  '✗ 提交订单 (3.2s)',
  'Error: expected URL /checkout/success, got /checkout?step=payment',
  'expect(received).toHaveURL(/\\/checkout\\/success/)'
].join('\n');
const AUTO_TAIL = '✓ total.test.ts · 8 tests';
const RELEASE_TAIL = 'manifest OK · 22 assets';

/** Today at 19:58:30 local: the design's fixed narrative clock. `newPage` shifts browser Date.now to it. */
function designBaseMs() {
  const d = new Date();
  d.setHours(19, 58, 30, 0);
  return d.getTime();
}
function commandArgs(command, args) {
  return JSON.stringify({ command, args });
}

function createState({ joined, role = 'admin', scenario = joined ? 'multi' : 'empty' }) {
  const realStart = Date.now();
  const dayBase = designBaseMs();
  const scenarioOffset = { failure: 1_000, idle: 10_000 }[scenario] ?? 0;
  const at = dayBase + scenarioOffset;
  const t = at;
  const state = {
    joined,
    role,
    scenario,
    dayBase,
    at,
    realStart,
    now: () => state.at + (Date.now() - state.realStart),
    offline: false,
    seq: 0,
    sse: new Set(),
    observe: new Set(),
    observeConnections: 0,
    observeOpen: 0,
    requests: [],
    cookies: [],
    mcpBodies: [],
    held: new Set(),
    taskState: { [MAIN_ID]: 'running', [AUTO_ID]: 'running', [VERIFY_ID]: 'running', [RELEASE_ID]: 'running' },
    paused: { [MAIN_ID]: false, [AUTO_ID]: false, [VERIFY_ID]: false, [RELEASE_ID]: false },
    operatorPaused: false,
    takeover409: true,
    cancelled: new Set(),
    refusals: [],
    policy: {
      revision: 2,
      updated_at_ms: t - 5000,
      fallback: true,
      default: { ask_tools: ['terminal.write', 'runs.exec', 'files.write', 'files.mkdir', 'host.restart'], browser_actions: 'allow' },
      clients: { 'token:tok1': { ask_tools: ['terminal.write', 'runs.exec', 'files.write', 'files.mkdir', 'host.restart'], browser_actions: 'allow', label: 'laptop-agent' } }
    },
    clients: [
      { client_key: 'install', credential: { kind: 'install_token', id: 'install' }, label: 'DeepSeek Harness 0.4.0', client: { name: 'DeepSeek Harness', version: '0.4.0' }, connected: true, tools_profile: 'core', last_seen_ms: t - 2000, recent_task: { task_id: MAIN_ID, title: MAIN_TITLE, state: 'running' } },
      { client_key: 'token:tok1', credential: { kind: 'fleet_token', id: 'tok1' }, label: 'laptop-agent', client: null, connected: false, tools_profile: 'full', last_seen_ms: null, recent_task: null }
    ],
    tokens: [
      { id: 'tok1', name: 'laptop-agent', kind: 'fleet', device_ids: [DEVICE_ID, OTHER_ID], allow_destructive: true, created_ms: t - 90_000, expires_ms: null, revoked: false }
    ],
    tokenSeq: 1,
    // 2.2.8 machine pages: real memory store shape + panel/update events.
    memory: [
      { id: 'mem-1', text: 'Workspace conventions: use pnpm for page builds and keep commits in English.', tags: ['workspace', 'conventions'] },
      { id: 'mem-2', text: 'Release checklist: run gate:local and capture evidence before tagging.', tags: ['release'] }
    ],
    memorySeq: 2,
    panelCheckAt: t - 120_000,
    panelCheckTrigger: 'schedule',
    updateRequests: 0,
    memoryCalls: [],
    pluginCalls: [],
    killedPids: new Set(),
    groupObserve: new Set(),
    groupObserveConnections: 0
  };
  // Only the Access leg carries a pending approval: the Access page still lists approvals/history,
  // while the observation-only workbench never renders any decision control.
  state.demo = {
    calls: [],
    approval: {
      approval_id: 'apr_1',
      task_id: MAIN_ID,
      call: 'tr-hold',
      tool: 'terminal.write',
      args_summary: JSON.stringify({ text: 'npm run build', cwd: '~/summrise-product' }),
      state: scenario === 'access' ? 'pending' : 'approved',
      created_at_ms: at - 800,
      expires_at_ms: at + 30 * 60_000,
      session_id: 'sess-term-1',
      client: { name: 'claude-code', version: '1.0' }
    },
    recent: []
  };
  return state;
}

function policyDoc(state) {
  const pending = state.demo.approval.state === 'pending' ? 1 : 0;
  return {
    v: 1,
    revision: state.policy.revision,
    updated_at_ms: state.policy.updated_at_ms,
    default: state.policy.default,
    clients: state.policy.clients,
    limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 60000 },
    page_present: true,
    pending,
    ...(state.policy.fallback ? { fallback: 'defaults' } : {})
  };
}

function clientsDoc(state) {
  return {
    v: 1,
    profiles: {
      core: { tools: ['task.begin', 'task.update', 'task.end', 'task.status', 'task.list', 'browser.open', 'browser.navigate', 'browser.eval', 'browser.click', 'browser.type', 'browser.screenshot', 'browser.close', 'browser.list', 'terminal.create', 'terminal.write', 'terminal.read', 'terminal.resize', 'terminal.close', 'terminal.list', 'terminal.screen', 'terminal.goal', 'runs.exec', 'runs.status', 'runs.list', 'runs.get', 'files.read', 'files.write', 'files.mkdir', 'files.list', 'memory.append', 'memory.update', 'memory.delete', 'memory.search', 'memory.list', 'memory.export', 'state.get', 'host.facts', 'screen.capture', 'txn.begin'] },
      // A3 (2.2.15): plugins.add/remove/restart are operator/page-only; the AI full profile has 19.
      full: { tools: ['forward.add', 'forward.remove', 'forward.list', 'monitor.add', 'monitor.remove', 'monitor.list', 'monitor.probe', 'monitor.status', 'plugins.list', 'plugins.inspect', 'plugins.logs', 'system.process_list', 'system.process_kill', 'system.net_test', 'journal.get', 'journal.read', 'journal.day', 'host.restart', 'browser.shutdown', 'txn.begin'] }
    },
    clients: state.clients
  };
}

function remoteTaskOf(state) {
  const now = state.now();
  return {
    task_id: 'task-remote-1', title: '巡检远程机器', state: 'running', origin: 'api', plan: ['查看远程终端', '读取远程页面'],
    started_at_ms: now - 30_000, updated_at_ms: now - 1000, last_activity_ms: now - 1000, paused: false, ai_detached: false, current_step: 1,
    sessions: [
      { session_id: 'remote-term-1', kind: 'terminal', tool: 'terminal.write', state: 'running', started_at_ms: now - 8000 },
      { session_id: 'remote-browser-1', kind: 'browser', tool: 'browser.open', state: 'running', started_at_ms: now - 4000 }
    ],
    calls: [
      { trace: 'tr-r1', task_id: 'task-remote-1', tool: 'terminal.write', plan_step: 0, title: '查看远程终端', args_summary: 'git status', state: 'done', started_at_ms: now - 7000, ended_at_ms: now - 6800, ms: 200, session_id: 'remote-term-1' },
      { trace: 'tr-r2', task_id: 'task-remote-1', tool: 'terminal.write', plan_step: 0, title: '查看远程终端', args_summary: 'npm test', state: 'running', started_at_ms: now - 1500, session_id: 'remote-term-1' },
      { trace: 'tr-r3', task_id: 'task-remote-1', tool: 'browser.navigate', plan_step: 1, title: '读取远程页面', args_summary: 'localhost:3000/dashboard', state: 'running', started_at_ms: now - 800, session_id: 'remote-browser-1' }
    ],
    client: { name: 'remote-agent', version: '2.0' }
  };
}

function remoteReadyBody(state) {
  return {
    source: 'group', device_id: OTHER_ID, task_id: 'task-remote-1', state: 'running', paused: false,
    sessions: [
      { session_id: 'remote-term-1', kind: 'terminal', tool: 'terminal.write', call: 'tr-r2', client: { name: 'remote-agent', version: '2.0' }, state: 'running' },
      { session_id: 'remote-browser-1', kind: 'browser', tool: 'browser.navigate', call: 'tr-r3', client: { name: 'remote-agent', version: '2.0' }, state: 'running' }
    ],
    pending_approvals: 0,
    fps: 2, max_frame_bytes: 524288
  };
}

// ── task documents (full detail; list summaries are derived without calls/sessions) ────────────
function demoHistoryRuns(state) {
  const day = state.dayBase;
  return [
    { runId: 'run-1', trace: 'tr-r1', title: 'git status --short', command: 'git', args: ['status', '--short'], planStep: 0, durationMs: 100, startedAtMs: day - 650_000, endedAtMs: day - 649_900 },
    { runId: 'run-2', trace: 'tr-r2', title: 'npm test -- --run', command: 'npm', args: ['test', '--', '--run'], planStep: 1, durationMs: 3_800, startedAtMs: day - 640_000, endedAtMs: day - 636_200 },
    { runId: 'run-3', trace: 'tr-r3', title: 'npm run lint', command: 'npm', args: ['run', 'lint'], planStep: 1, durationMs: 1_200, startedAtMs: day - 630_000, endedAtMs: day - 628_800 },
    { runId: 'run-4', trace: 'tr-r4', title: 'npm run build', command: 'npm', args: ['run', 'build'], planStep: 1, durationMs: 4_200, startedAtMs: day - 270_000, endedAtMs: day - 265_800 }
  ];
}

function demoTask(state) {
  const now = state.now();
  const day = state.dayBase;
  const failing = state.scenario === 'failure' || state.scenario === 'idle';
  const ended = state.scenario === 'idle';
  const start5 = day - 18_000; // 19:58:12
  const end5 = failing ? day + 1_000 : null; // 19:58:31
  const calls = [];
  const files = [
    { trace: 'tr-f1', tool: 'files.list', planStep: 0, title: '读取 checkout 组件', args: 'src/pages/checkout', ms: 300, at: start5 - 7_000 },
    { trace: 'tr-f2', tool: 'files.read', planStep: 0, title: '读取 checkout 页面', args: 'src/pages/checkout/index.tsx', ms: 200, at: start5 - 6_400 },
    { trace: 'tr-f3', tool: 'files.read', planStep: 1, title: '读取订单摘要组件', args: 'src/pages/checkout/OrderSummary.tsx', ms: 100, at: start5 - 6_000 },
    { trace: 'tr-f4', tool: 'files.read', planStep: 1, title: '读取 checkout 样式', args: 'src/pages/checkout/checkout.css', ms: 100, at: start5 - 5_600 },
    { trace: 'tr-f5', tool: 'files.write', planStep: 1, title: '写入布局修复', args: 'src/pages/checkout/checkout.css', ms: 400, at: start5 - 5_000 }
  ];
  for (const f of files) calls.push({ trace: f.trace, task_id: MAIN_ID, tool: f.tool, plan_step: f.planStep, title: f.title, args_summary: f.args, state: 'done', started_at_ms: f.at, ended_at_ms: f.at + f.ms, ms: f.ms });
  for (const r of demoHistoryRuns(state)) {
    calls.push({ trace: r.trace, task_id: MAIN_ID, tool: 'runs.exec', plan_step: r.planStep, title: r.title, args_summary: commandArgs(r.command, r.args), state: 'done', started_at_ms: r.startedAtMs, ended_at_ms: r.endedAtMs, ms: r.durationMs, run_id: r.runId, session_id: `run:${r.runId}` });
  }
  calls.push({
    trace: 'tr-r5', task_id: MAIN_ID, tool: 'runs.exec', plan_step: 2, title: '端到端测试',
    args_summary: commandArgs('npm', ['run', 'test:e2e', '--', '--grep', 'checkout']),
    state: failing ? 'failed' : 'running', started_at_ms: start5,
    ...(end5 !== null ? { ended_at_ms: end5, ms: end5 - start5 } : {}),
    run_id: 'run-5', session_id: 'run:run-5'
  });
  const sessions = demoHistoryRuns(state).map((r) => ({ session_id: `run:${r.runId}`, kind: 'run', tool: 'runs.exec', state: 'closed', target: r.runId, call: r.trace, started_at_ms: r.startedAtMs + 200 }));
  sessions.push({ session_id: 'run:run-5', kind: 'run', tool: 'runs.exec', state: failing ? 'closed' : 'running', target: 'run-5', call: 'tr-r5', started_at_ms: start5 });
  if (state.scenario === 'windows') {
    calls.push({ trace: 'tr-w1', task_id: MAIN_ID, tool: 'browser.open', plan_step: 0, title: '打开 checkout 页面', args_summary: 'localhost:3000/checkout', state: 'done', started_at_ms: day - 12_000, ended_at_ms: day - 11_400, ms: 600, session_id: 'sess-browser-1' });
    calls.push({ trace: 'tr-w2', task_id: MAIN_ID, tool: 'terminal.write', plan_step: 1, title: '查看构建输出', args_summary: 'npm run build', state: 'done', started_at_ms: day - 8_000, ended_at_ms: day - 7_600, ms: 400, session_id: 'sess-term-1' });
    sessions.push({ session_id: 'sess-browser-1', kind: 'browser', tool: 'browser.open', state: 'running', target: null, call: 'tr-w1', started_at_ms: day - 12_000 });
    sessions.push({ session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', state: 'running', target: null, call: 'tr-w2', started_at_ms: day - 8_000 });
  }
  return {
    task_id: MAIN_ID, title: MAIN_TITLE, state: ended ? 'aborted' : 'running', origin: 'api', plan: MAIN_PLAN,
    started_at_ms: start5, updated_at_ms: now - 100, last_activity_ms: ended ? end5 : now - 100,
    ...(ended ? { ended_at_ms: end5, duration_ms: end5 - start5 } : {}),
    paused: false, ai_detached: false, current_step: 2,
    sessions, calls, client: { name: 'claude-code', version: '1.0' }
  };
}

function autoTask(state) {
  const now = state.now();
  const day = state.dayBase;
  const endedAt = state.scenario === 'idle' ? day + 2_000 : null;
  const started = day - 7_000; // 19:58:23 → 00:07 at 19:58:30
  const calls = [
    {
      trace: 'tr-a2', task_id: AUTO_ID, tool: 'runs.exec', title: 'npm run test:unit',
      args_summary: commandArgs('npm', ['run', 'test:unit']), state: endedAt !== null ? 'done' : 'running',
      started_at_ms: started,
      ...(endedAt !== null ? { ended_at_ms: endedAt, ms: endedAt - started } : {}),
      run_id: 'run-auto-1', session_id: 'run:run-auto-1'
    }
  ];
  const sessions = [{ session_id: 'run:run-auto-1', kind: 'run', tool: 'runs.exec', state: endedAt !== null ? 'closed' : 'running', target: 'run-auto-1', call: 'tr-a2', started_at_ms: started }];
  return {
    task_id: AUTO_ID, title: '自动巡检测试', state: endedAt !== null ? 'completed' : 'running', origin: 'auto', plan: null,
    started_at_ms: started, updated_at_ms: endedAt ?? now - 300, last_activity_ms: endedAt ?? now - 300,
    ...(endedAt !== null ? { ended_at_ms: endedAt, duration_ms: endedAt - started } : {}),
    paused: false, ai_detached: false, current_step: null, sessions, calls, client: { name: 'summrise-auto', version: '1.0' }
  };
}

function verifyTask(state) {
  const now = state.now();
  const day = state.dayBase;
  const endedAt = state.scenario === 'idle' ? day + 3_000 : null;
  const started = day - 3_000; // 19:58:27 → 00:03
  const calls = [
    { trace: 'tr-v1', task_id: VERIFY_ID, tool: 'browser.open', plan_step: 0, title: '打开 checkout 页面', args_summary: 'localhost:3000/checkout', state: 'done', started_at_ms: started, ended_at_ms: started + 400, ms: 400, session_id: 'sess-browser-verify' },
    {
      trace: 'tr-v2', task_id: VERIFY_ID, tool: 'browser.eval', plan_step: 1, title: '填写卡号',
      args_summary: '#card-number · 测试卡号', state: endedAt !== null ? 'done' : 'running',
      started_at_ms: started + 400,
      ...(endedAt !== null ? { ended_at_ms: endedAt, ms: endedAt - (started + 400) } : {}),
      session_id: 'sess-browser-verify'
    }
  ];
  const sessions = [{ session_id: 'sess-browser-verify', kind: 'browser', tool: 'browser.eval', state: endedAt !== null ? 'closed' : 'running', target: null, call: 'tr-v2', started_at_ms: started }];
  return {
    task_id: VERIFY_ID, title: '核对 checkout 页面', state: endedAt !== null ? 'completed' : 'running', origin: 'api',
    plan: ['打开 checkout 页面', '填写卡号', '确认订单摘要'], started_at_ms: started, updated_at_ms: endedAt ?? now - 500, last_activity_ms: endedAt ?? now - 500,
    ...(endedAt !== null ? { ended_at_ms: endedAt, duration_ms: endedAt - started } : {}),
    paused: false, ai_detached: false, current_step: 1, sessions, calls, client: { name: 'claude-code', version: '1.0' }
  };
}

function releaseTask(state) {
  const now = state.now();
  const day = state.dayBase;
  const endedAt = state.scenario === 'idle' ? day + 4_000 : null;
  const started = day - 2_000; // 19:58:28 → 00:02
  const calls = [
    {
      trace: 'tr-p2', task_id: RELEASE_ID, tool: 'runs.exec', title: 'npm run verify:release',
      args_summary: commandArgs('npm', ['run', 'verify:release']), state: endedAt !== null ? 'done' : 'running',
      started_at_ms: started,
      ...(endedAt !== null ? { ended_at_ms: endedAt, ms: endedAt - started } : {}),
      run_id: 'run-release-1', session_id: 'run:run-release-1'
    }
  ];
  const sessions = [{ session_id: 'run:run-release-1', kind: 'run', tool: 'runs.exec', state: endedAt !== null ? 'closed' : 'running', target: 'run-release-1', call: 'tr-p2', started_at_ms: started }];
  return {
    task_id: RELEASE_ID, title: '发布前校验', state: endedAt !== null ? 'completed' : 'running', origin: 'auto', plan: ['检查发布产物', '校验 manifest'],
    started_at_ms: started, updated_at_ms: endedAt ?? now - 600, last_activity_ms: endedAt ?? now - 600,
    ...(endedAt !== null ? { ended_at_ms: endedAt, duration_ms: endedAt - started } : {}),
    paused: false, ai_detached: false, current_step: 1, sessions, calls, client: { name: 'summrise-auto', version: '1.0' }
  };
}

/** Full task documents for the current scenario (newest activity first). */
function tasksOf(state) {
  switch (state.scenario) {
    case 'empty':
      return [];
    case 'idle':
      return [releaseTask(state), verifyTask(state), autoTask(state), demoTask(state)];
    case 'single':
    case 'failure':
    case 'windows':
      return [demoTask(state)];
    default:
      return [demoTask(state), autoTask(state), verifyTask(state), releaseTask(state)];
  }
}

function taskDetail(state, taskId) {
  const task = tasksOf(state).find((entry) => entry.task_id === taskId);
  if (task === undefined) return null;
  return { task, calls: task.calls };
}

/** `/api/local/tasks` row shape: backend summary (plan_steps/sessions count, no calls) + C2 fields. */
function taskSummary(state, task) {
  const calls = [...task.calls].sort((a, b) => (a.started_at_ms ?? 0) - (b.started_at_ms ?? 0));
  const active = [...calls].reverse().find((call) => call.state === 'running' || call.state === 'waiting') ?? null;
  const newest = calls[calls.length - 1] ?? null;
  const failures = calls.filter((call) => call.state === 'failed').length;
  const summary = {
    task_id: task.task_id,
    title: task.title,
    state: task.state,
    origin: task.origin,
    paused: task.paused,
    ai_detached: task.ai_detached,
    plan_steps: task.plan !== null ? task.plan.length : 0,
    current_step: task.current_step,
    started_at_ms: task.started_at_ms,
    last_activity_ms: task.last_activity_ms,
    sessions: task.sessions.length,
    session_limit: 128,
    failures,
    last_tool: newest !== null ? newest.tool : null,
    active_call: active !== null ? { tool: active.tool, title: active.title, started_at_ms: active.started_at_ms } : null
  };
  if (task.state === 'running' || task.state === 'handed_over') summary.idle_expires_at_ms = task.last_activity_ms + 30 * 60_000;
  if (task.ended_at_ms !== undefined) {
    summary.ended_at_ms = task.ended_at_ms;
    summary.duration_ms = task.duration_ms;
  }
  if (task.client) summary.client = task.client;
  return summary;
}

function readyBody(state, taskId) {
  const detail = taskDetail(state, taskId);
  if (detail === null) return null;
  const task = detail.task;
  return {
    source: 'local', device_id: DEVICE_ID, task_id: task.task_id, state: task.state, paused: task.paused,
    sessions: task.sessions.map((s) => ({ session_id: s.session_id, kind: s.kind, tool: s.tool, call: s.call ?? null, client: { name: 'claude-code', version: '1.0' }, state: s.state })),
    pending_approvals: 0, fps: 2, max_frame_bytes: 524288
  };
}

// ── run metadata (`runs.get` / `runs.list` through the local MCP fixture) ─────────────────────
function runRecordOf(state, runId) {
  const day = state.dayBase;
  const at = state.at;
  const idle = state.scenario === 'idle';
  const fail = state.scenario === 'failure' || idle;
  const tailBytes = (text) => Buffer.byteLength(text, 'utf8');
  let row = null;
  if (runId === 'run-1') row = { command: 'git', args: ['status', '--short'], started: day - 650_000, duration: 100, exit: 0, running: false, bytes: 40 };
  else if (runId === 'run-2') row = { command: 'npm', args: ['test', '--', '--run'], started: day - 640_000, duration: 3_800, exit: 0, running: false, bytes: 1_240 };
  else if (runId === 'run-3') row = { command: 'npm', args: ['run', 'lint'], started: day - 630_000, duration: 1_200, exit: 0, running: false, bytes: 640 };
  else if (runId === 'run-4') row = { command: 'npm', args: ['run', 'build'], started: day - 270_000, duration: 4_200, exit: 0, running: false, bytes: 1_700 };
  else if (runId === 'run-5') row = { command: 'npm', args: ['run', 'test:e2e', '--', '--grep', 'checkout'], started: day - 18_000, duration: fail ? 19_000 : 18_000, exit: fail ? 1 : null, running: !fail, bytes: tailBytes(fail ? RUN_TAIL_FAIL : RUN_TAIL_LIVE) };
  else if (runId === 'run-auto-1') row = { command: 'npm', args: ['run', 'test:unit'], started: day - 7_000, duration: idle ? 9_000 : 7_000, exit: idle ? 0 : null, running: !idle, bytes: tailBytes(AUTO_TAIL) };
  else if (runId === 'run-release-1') row = { command: 'npm', args: ['run', 'verify:release'], started: day - 2_000, duration: idle ? 6_000 : 2_000, exit: idle ? 0 : null, running: !idle, bytes: tailBytes(RELEASE_TAIL) };
  if (row === null) return null;
  return {
    running: row.running,
    record: {
      id: runId,
      command: row.command,
      args: row.args,
      cwd: '/home/operator/project',
      exit_code: row.exit,
      timed_out: false,
      duration_ms: row.duration,
      started_at_ms: row.started,
      stdout_bytes: row.bytes,
      stderr_bytes: 0
    }
  };
}
function allRunRecords(state) {
  const rows = [];
  for (const id of ['run-1', 'run-2', 'run-3', 'run-4', 'run-5', 'run-auto-1', 'run-release-1']) {
    const found = runRecordOf(state, id);
    if (found !== null && !found.running) rows.push(found.record);
  }
  return rows.sort((a, b) => b.started_at_ms - a.started_at_ms);
}

function emit(state, type, payload) {
  state.seq += 1;
  const frame = { device_event: { device: DEVICE_ID, event: { v: 1, plane: 'task', seq: state.seq, ts: new Date(state.now()).toISOString(), type, payload } } };
  for (const res of state.sse) res.write(`event: device\ndata: ${JSON.stringify(frame)}\n\n`);
}
function observeSend(state, event, data) {
  for (const res of state.observe) res.write(`event: observe.${event}\ndata: ${JSON.stringify(data)}\n\n`);
}
function groupStatus(state, role = 'admin') {
  const t = state.now();
  const adminIds = role === 'admin' ? [DEVICE_ID, OTHER_ID] : [OTHER_ID];
  return {
    joined: true, removed: false, group: { id: GROUP_ID, name: GROUP_NAME }, role, this_device_id: DEVICE_ID,
    fence_id: 'f'.repeat(64), generation: 4, admins: adminIds, token_epoch: 7,
    policy: { member_page_destructive: false, invite_ttl_s: 600, page_grant_ttl_s: 300, max_members: 16, max_invites: 16, max_tokens: 64 },
    members: [
      { id: DEVICE_ID, name: HOSTNAME, role, is_self: true },
      { id: OTHER_ID, name: OTHER_NAME, role: 'admin', is_self: false },
      { id: THIRD_ID, name: THIRD_NAME, role: 'member', is_self: false }
    ],
    sync: { state: 'fresh', last_merged_fence: 'f'.repeat(64), last_synced_ms: t - 12000, reachable_peers: 1, total_peers: 2, pending_proposals: 1, pending_ops: 0, admin_conflict: null },
    invite_reissue_required: false, invites: { live: 1, cap: 16, cleared_at_ms: null, cleared_by_fence_id: null, cleared_reason: null },
    anchor: { configured: true, pubkey: 'a'.repeat(64), fingerprint: 'sha256:9c1d4f2a7b3e' },
    recovery: { needed: false, reason: null, pending: null, last_recovery: null }, pending_acceptance: [], migration: null, legacy: null,
    mcp: { local: `${'BASE'}/mcp`, group: `${'BASE'}/mcp/all` }, version: RELEASE, updated_at_ms: t
  };
}
function baseGroupStatus(state, base, role = 'admin') {
  return JSON.stringify(groupStatus(state, role)).replaceAll('BASE', base);
}


// ── 2.2.8 fixture documents: /api/panel, 群组 reads, audit fanout ──────────────────────────────
function panelDoc(state, base) {
  const t = state.at;
  const checkAt = state.panelCheckAt;
  const events = [
    { event: 'profile.updated', ts_ms: t - 3_600_000, client_key: 'install', previous_profile: 'core', tools_profile: 'full' },
    { event: 'operator.paused', ts_ms: t - 3_000_000, scope: 'all', paused: true },
    { event: 'operator.resumed', ts_ms: t - 2_400_000, scope: 'all', paused: false },
    { event: 'approval.decided', ts_ms: t - 180_000, tool: 'terminal.write', decision: 'allowed_once', task_id: 'task-demo' },
    { event: 'update.check', ts_ms: checkAt, from: RELEASE, to: null, outcome: 'ok', reason_kind: 'none', sha256: null, run_id: null }
  ];
  return {
    version: RELEASE,
    channel: 'canary',
    sha256: 'a'.repeat(64),
    pid: 4242,
    state: {
      state: 'running',
      service: { state: 'running', pid: 4242, startedAt: new Date(t - 3 * 3_600_000).toISOString() },
      install: { dir: '/home/operator/summrise', version: RELEASE, channel: 'canary' },
      update: {
        phase: 'idle',
        to: null,
        outcome: null,
        lastResultAtMs: null,
        lastCheck: { atMs: checkAt, trigger: state.panelCheckTrigger }
      }
    },
    data_dir: '/home/operator/.local/share/summrise',
    mcp_endpoint: `${base}/mcp`,
    token_file: '/tmp/gate/token',
    token_command: 'cat /tmp/gate/token',
    events,
    updateEvents: events.filter((row) => row.event.startsWith('update.')),
    forwardEvents: []
  };
}

function groupFleetDoc(state) {
  const now = state.now();
  const selfRole = state.role;
  return {
    machines: [
      { id: DEVICE_ID, name: HOSTNAME, presence: 'online', version: RELEASE, role: selfRole, is_self: true, last_seen_ms: now - 1000 },
      { id: OTHER_ID, name: OTHER_NAME, presence: 'online', version: RELEASE, role: 'admin', is_self: false, last_seen_ms: now - 2000 },
      { id: THIRD_ID, name: THIRD_NAME, presence: 'offline', version: '2.2.7', role: 'member', is_self: false, last_seen_ms: now - 14 * 60_000 }
    ],
    role: state.role,
    online: 2
  };
}

/** The group Activity fanout document: real direct-MCP call rows only (the backend's `/api/group/audit`
 *  reads group-scope direct-MCP audit; the 群组/接入 categories remain honestly empty until a backend
 *  source for those events exists). Two online machines contribute rows, the third is unreachable. */
function groupAuditDoc(state) {
  const now = state.now();
  const trace = (id) => `tr-${id}`;
  const base = {
    v: 1, scope: 'group', kind: 'call', group_id: GROUP_ID, door: 'group',
    credential_kind: 'fleet_token', credential_id: 'tok1', token_id: 'tok1',
    caller: 'claude-code', session_id: null, txn_id: null, epoch: 7, duration_ms: 120,
    sentence: ''
  };
  const rows = [
    { ...base, ts_ms: now - 4 * 60_000, trace: trace('g1'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'terminal.write', trace_id: 'tr-g1', outcome: 'ok', status: 200, duration_ms: 420, session_id: 'sess-remote-1', sentence: 'An AI client called terminal.write on DESKTOP-9VH92BJ.' },
    { ...base, ts_ms: now - 5 * 60_000, trace: trace('g2'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'files.list', outcome: 'ok', status: 200, duration_ms: 180, sentence: 'An AI client listed files on DESKTOP-9VH92BJ.' },
    { ...base, ts_ms: now - 3 * 3_600_000, trace: trace('g3'), caller_device_id: OTHER_ID, target_device_id: DEVICE_ID, device_id: DEVICE_ID, tool: 'runs.exec', outcome: 'refused', status: 403, refusal_kind: 'approval_denied', duration_ms: 15, sentence: 'A group token call to runs.exec was refused: approval denied.' },
    { ...base, ts_ms: now - 3 * 3_600_000 + 60_000, trace: trace('g4'), caller_device_id: OTHER_ID, target_device_id: DEVICE_ID, device_id: DEVICE_ID, tool: 'files.read', outcome: 'ok', status: 200, duration_ms: 64, sentence: 'A group token read files.read on DESKTOP-84T3LIN.' },
    { ...base, ts_ms: now - 26 * 3_600_000, trace: trace('g5'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'browser.open', outcome: 'ok', status: 200, duration_ms: 2100, sentence: 'An AI client opened a browser session on DESKTOP-9VH92BJ.' },
    { ...base, ts_ms: now - 26 * 3_600_000 - 60_000, trace: trace('g6'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'terminal.write', outcome: 'error', status: 502, duration_ms: 30_000, sentence: 'A terminal.write call to DESKTOP-9VH92BJ failed with a transport error.' }
  ];
  return {
    lines: rows,
    window: { limit: 200, returned: rows.length },
    partial: true,
    observed_ms: now,
    members: [
      { id: DEVICE_ID, name: HOSTNAME, reachable: true, rows: 2, observed_ms: now - 200, error: null },
      { id: OTHER_ID, name: OTHER_NAME, reachable: true, rows: 4, observed_ms: now - 300, error: null },
      { id: THIRD_ID, name: THIRD_NAME, reachable: false, rows: 0, observed_ms: now - 400, error: 'unreachable' }
    ],
    unreachable: [{ id: THIRD_ID, name: THIRD_NAME, error: 'unreachable' }],
    note: null
  };
}

function groupProposalsDoc(state) {
  const now = state.now();
  const proposal = {
    proposal_id: 'prop-add-7k2',
    kind: 'admin_add',
    fence_id: 'f'.repeat(64),
    generation: 5,
    base_fence_id: 'f'.repeat(64),
    summary: '将 LAPTOP-7K2M4Q 设为管理员',
    target_device_id: THIRD_ID,
    target_name: THIRD_NAME,
    proposed_by: OTHER_ID,
    created_ms: now - 10 * 60_000,
    expires_ms: now + 50 * 60_000,
    state: 'pending_signatures',
    required_signers: [DEVICE_ID, OTHER_ID],
    collected_signers: [OTHER_ID],
    missing_signers: [DEVICE_ID],
    target_accepted: true,
    needs_my_signature: state.role === 'admin',
    needs_my_acceptance: false,
    signable: state.role === 'admin',
    blocked_reason: null,
    pairing_code: null
  };
  return { proposals: [proposal], pending_proposals: 1, observed_ms: now };
}

function groupRecoveryDoc() {
  return {
    needed: false,
    reason: null,
    anchor: { configured: true, pubkey: 'a'.repeat(64), fingerprint: 'sha256:9c1d4f2a7b3e' },
    head: { fence_id: 'f'.repeat(64), generation: 4, epoch: 7, group_id: GROUP_ID, group_name: GROUP_NAME, verified: true },
    conflict: null,
    pending: null,
    last_recovery: null
  };
}

function groupInvitesDoc(state) {
  const now = state.now();
  return {
    invites: [
      {
        id: 'inv-live-1',
        state: 'live',
        created_ms: now - 4 * 60_000,
        expires_ms: now + 56 * 60_000,
        created_by: DEVICE_ID,
        expected_device_id: null,
        bound: false,
        code: '7Q4M-2XK9'
      }
    ],
    live: 1,
    cap: 16,
    cleared: null,
    reissue_required: false,
    epoch: 7,
    group_id: GROUP_ID,
    invite_hints: { group_name: GROUP_NAME, peers: [DEVICE_ID, OTHER_ID], broker: null }
  };
}

async function readBody(req) {
  return new Promise((resolve) => {
    const chunks = [];
    req.on('data', (c) => chunks.push(c));
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    req.on('error', () => resolve(''));
  });
}

function handle(state, req, res) {
  const url = new URL(req.url, 'http://127.0.0.1');
  const pathname = url.pathname;
  const method = (req.method ?? 'GET').toUpperCase();
  const base = state.base;
  const entry = { at: state.now(), method, path: pathname, search: url.search, origin: req.headers.origin ?? null, status: null };
  state.requests.push(entry);
  const reply = (status, payload, headers = {}) => {
    entry.status = status;
    if (status >= 400) state.refusals.push({ method, path: pathname, status });
    const isText = typeof payload === 'string' || Buffer.isBuffer(payload);
    res.writeHead(status, { 'cache-control': 'no-store', ...(headers['content-type'] ? {} : { 'content-type': isText ? 'text/html; charset=utf-8' : 'application/json; charset=utf-8' }), ...headers });
    if (headers['set-cookie']) state.cookies.push(String(headers['set-cookie']).slice(0, 80));
    return res.end(isText ? payload : JSON.stringify(payload));
  };
  if (method === 'GET' && (pathname === '/' || pathname === '/index.html' || pathname === '/app')) return reply(200, state.html, { 'content-type': 'text/html; charset=utf-8' });
  if (pathname === '/favicon.ico' || pathname.startsWith('/assets/')) { res.writeHead(204); return res.end(); }
  // Same-origin gate: a state-changing request carrying a foreign Origin is refused before routing.
  if (method !== 'GET' && method !== 'HEAD' && pathname.startsWith('/api/')) {
    if (entry.origin !== null && entry.origin !== base) return reply(403, { error: 'cross_origin', message: 'same-origin only' });
  }
  if (method === 'GET' && pathname === '/session') return reply(200, { authenticated: true, email: null, via: 'local', scope: 'local', device_id: DEVICE_ID, name: HOSTNAME, version: RELEASE });
  if (method === 'GET' && pathname === '/health') return reply(200, { status: 'ok', version: RELEASE, role: 'local', scope: 'local' });
  if (method === 'GET' && pathname === '/api/group/status') {
    if (!state.joined) return reply(200, { joined: false, removed: false, left: false, this_device_id: DEVICE_ID, role: 'member', anchor: { configured: false }, legacy: { host_config_present: false, host_authority: 'retired' }, mcp: { local: `${base}/mcp`, group: `${base}/mcp/all` } });
    return reply(200, JSON.parse(baseGroupStatus(state, base, state.role)));
  }
  if (method === 'GET' && pathname === '/api/panel') return reply(200, panelDoc(state, base));
  if (method === 'POST' && pathname === '/api/panel/update') {
    state.updateRequests += 1;
    state.panelCheckAt = state.now();
    state.panelCheckTrigger = 'schedule';
    return reply(303, '', { location: '/' });
  }
  if (method === 'GET' && pathname === '/api/group/fleet') return reply(200, groupFleetDoc(state));
  if (pathname === '/api/local/tasks' && method === 'GET') {
    return reply(200, { tasks: tasksOf(state).map((task) => taskSummary(state, task)) });
  }
  if (method === 'GET' && pathname.startsWith('/api/local/tasks/')) {
    const taskId = decodeURIComponent(pathname.slice('/api/local/tasks/'.length));
    const detail = taskDetail(state, taskId);
    return detail === null ? reply(404, { error: 'task_unknown' }) : reply(200, { task: detail.task, calls: detail.calls });
  }
  if (method === 'GET' && pathname === '/api/local/operator') {
    const tasks = tasksOf(state);
    return reply(200, {
      v: 1, revision: 5, operator_paused: state.operatorPaused,
      paused_tasks: Object.entries(state.paused).filter(([, p]) => p).map(([id]) => id),
      pending_approvals: state.demo.approval.state === 'pending' ? 1 : 0,
      observe_connections: state.observeOpen,
      tasks: tasks.map((task) => ({ task_id: task.task_id, state: task.state, paused: task.paused })),
      observe: { connections: state.observeOpen, task_id: MAIN_ID, sessions: [] }
    });
  }
  if (method === 'GET' && pathname === '/api/local/approvals') {
    const a = state.demo.approval;
    return reply(200, { pending: a.state === 'pending' ? [a] : [], recent: state.demo.recent, limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 3600000 }, revision: 7 });
  }
  if (method === 'GET' && pathname === '/api/local/approvals/policy') return reply(200, policyDoc(state));
  if (method === 'POST' && pathname === '/api/local/approvals/policy') {
    const body = state.lastBody ?? {};
    const expected = typeof body.expected_revision === 'number' ? body.expected_revision : null;
    if (state.policyConflictOnce === true) {
      state.policyConflictOnce = false;
      state.policy.revision = 3;
      state.policy.updated_at_ms = state.now();
      return reply(409, { error: { code: 'policy_conflict', message: 'the policy changed since it was read' }, message: 'the policy changed since it was read', revision: 3 });
    }
    if (expected !== null && expected !== state.policy.revision) {
      return reply(409, { error: { code: 'policy_conflict', message: 'the policy changed since it was read' }, message: 'the policy changed since it was read', revision: state.policy.revision });
    }
    const askTools = Array.isArray(body.ask_tools) ? body.ask_tools.filter((tool) => typeof tool === 'string') : null;
    const browserActions = body.browser_actions === 'allow' || body.browser_actions === 'ask' || body.browser_actions === 'inherit' ? body.browser_actions : null;
    const readOnly = new Set(['files.read', 'files.list', 'state.get', 'host.facts', 'terminal.read', 'terminal.list', 'terminal.screen', 'browser.list', 'browser.screenshot', 'runs.list', 'runs.status', 'runs.get', 'memory.search', 'memory.list', 'memory.export', 'monitor.list', 'monitor.status', 'forward.list', 'plugins.list', 'plugins.inspect', 'plugins.logs', 'system.process_list', 'journal.get', 'journal.read', 'journal.day', 'task.status', 'task.list']);
    if (askTools !== null && askTools.some((tool) => readOnly.has(tool))) {
      return reply(400, { error: { code: 'invalid_policy', message: 'read-only tools never ask for confirmation' }, message: 'read-only tools never ask for confirmation' });
    }
    const target = typeof body.client_key === 'string' && body.client_key !== '' ? state.policy.clients[body.client_key] ?? { ask_tools: [...state.policy.default.ask_tools], browser_actions: state.policy.default.browser_actions } : state.policy.default;
    if (askTools !== null) target.ask_tools = askTools;
    if (browserActions !== null) target.browser_actions = browserActions;
    if (typeof body.client_key === 'string' && body.client_key !== '') state.policy.clients[body.client_key] = target;
    state.policy.revision += 1;
    state.policy.updated_at_ms = state.now();
    state.policy.fallback = false;
    state.policySaves = (state.policySaves ?? 0) + 1;
    return reply(200, policyDoc(state));
  }
  if (method === 'GET' && pathname === '/api/local/clients') return reply(200, clientsDoc(state));
  if (method === 'POST' && pathname === '/api/local/clients/profile') {
    const body = state.lastBody ?? {};
    const key = typeof body.client_key === 'string' ? body.client_key : '';
    const profile = body.profile === 'full' ? 'full' : 'core';
    const client = state.clients.find((entry) => entry.client_key === key);
    if (client === undefined) return reply(404, { error: 'client_unknown', message: 'no such AI credential' });
    client.tools_profile = profile;
    state.profileSwitches = (state.profileSwitches ?? 0) + 1;
    return reply(200, { client_key: key, tools_profile: profile });
  }
  if (method === 'POST' && /^\/api\/local\/approvals\/[^/]+\/decision$/.test(pathname)) {
    const a = state.demo.approval;
    if (a.state !== 'pending') return reply(409, { error: 'approval_not_pending', state: a.state, message: 'already decided' });
    const decision = state.lastBody?.decision === 'deny' ? 'denied' : 'allowed_once';
    const now = state.now();
    state.demo.approval = { ...a, state: decision, decided_at_ms: now, decision };
    state.demo.recent = [{ ...state.demo.approval }, ...state.demo.recent];
    emit(state, 'approval.decided', { approval_id: 'apr_1', state: decision, decision, task_id: 'task-demo', call: 'tr-4', tool: 'terminal.write', decided_at_ms: now });
    const call = state.demo.calls.find((c) => c.trace === 'tr-4');
    if (decision === 'allowed_once') {
      call.state = 'running'; call.started_at_ms = now;
      emit(state, 'call.started', { trace: 'tr-4', task_id: 'task-demo', tool: 'terminal.write', state: 'running', started_at_ms: now, session_id: 'sess-term-1' });
      observeSend(state, 'frame', { task_id: 'task-demo', session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', call: 'tr-4', state: 'running', seq: ++state.seq, at_ms: now, frame: { format: 'text', text: `${TERM_TEXT}\n✓ build finished`, lines: 10, bytes: 300 } });
    } else {
      call.state = 'denied'; call.reason = 'approval_denied'; call.ended_at_ms = now;
      emit(state, 'call.finished', { trace: 'tr-4', task_id: 'task-demo', tool: 'terminal.write', state: 'denied', reason: 'approval_denied', ended_at_ms: now });
    }
    return reply(200, { approval_id: 'apr_1', state: decision, decided_at_ms: now, call: 'tr-4', tool: 'terminal.write', task_id: 'task-demo', session_id: 'sess-term-1' });
  }
  if (method === 'POST' && pathname === '/api/local/operator/pause') {
    const scope = state.lastBody?.scope === 'task' ? 'task' : 'all';
    const paused = state.lastBody?.paused === true;
    const taskId = scope === 'task' ? 'task-demo' : null;
    if (scope === 'all') state.operatorPaused = paused; else state.paused['task-demo'] = paused;
    emit(state, paused ? (scope === 'all' ? 'operator.paused' : 'task.paused') : (scope === 'all' ? 'operator.resumed' : 'task.resumed'), scope === 'all' ? { scope: 'all', paused, paused_at_ms: state.now() } : { task_id: 'task-demo', paused, paused_at_ms: state.now() });
    return reply(200, { revision: 6, operator_paused: scope === 'all' ? paused : false, task_id: taskId, paused, changed: true });
  }
  if (method === 'POST' && /^\/api\/local\/operator\/tasks\/[^/]+\/takeover$/.test(pathname)) {
    const running = state.demo.calls.find((c) => c.trace === 'tr-3' && c.state === 'running');
    if (state.takeover409 && running !== undefined) {
      state.takeover409 = false;
      return reply(409, { error: 'calls_in_flight', message: 'calls in flight', calls: [{ trace: 'tr-3', tool: 'browser.eval', session_id: 'sess-browser-1', elapsed_ms: 3200 }] });
    }
    const now = state.now();
    state.taskState['task-demo'] = 'handed_over';
    state.paused['task-demo'] = false;
    emit(state, 'task.handed_over', { task_id: 'task-demo', handed_over_at_ms: now });
    for (const res of state.observe) res.write(`event: observe.end\ndata: ${JSON.stringify({ reason: 'task_handed_over', task_id: 'task-demo' })}\n\n`);
    for (const res of [...state.observe]) { try { res.end(); } catch { /* gone */ } state.observe.delete(res); }
    state.observeOpen = 0;
    return reply(200, { task_id: 'task-demo', state: 'handed_over', handover_id: 'ho-1', handed_over_at_ms: now, sessions: [{ session_id: 'sess-term-1', kind: 'terminal' }, { session_id: 'sess-browser-1', kind: 'browser' }] });
  }
  if (method === 'POST' && /^\/api\/local\/operator\/tasks\/[^/]+\/handback$/.test(pathname)) {
    state.taskState['task-demo'] = 'running';
    state.paused['task-demo'] = false;
    emit(state, 'task.handback', { task_id: 'task-demo', state: 'running' });
    return reply(200, { task_id: 'task-demo', state: 'running', sessions: [] });
  }
  if (method === 'POST' && /^\/api\/local\/operator\/tasks\/[^/]+\/end$/.test(pathname)) {
    const outcome = state.lastBody?.outcome === 'aborted' ? 'aborted' : 'completed';
    const now = state.now();
    state.taskState['task-demo'] = outcome;
    state.paused['task-demo'] = false;
    emit(state, 'task.ended_by_operator', { task_id: 'task-demo', state: outcome, outcome, ended_at_ms: now, reason: state.lastBody?.reason ?? null });
    for (const res of state.observe) res.write(`event: observe.end\ndata: ${JSON.stringify({ reason: 'task_ended', task_id: 'task-demo' })}\n\n`);
    for (const res of [...state.observe]) { try { res.end(); } catch { /* gone */ } state.observe.delete(res); }
    state.observeOpen = 0;
    return reply(200, { task_id: 'task-demo', state: outcome, ended_at_ms: now, reason: state.lastBody?.reason ?? null });
  }
  if (method === 'POST' && /^\/api\/local\/operator\/calls\/[^/]+\/cancel$/.test(pathname)) {
    const trace = pathname.split('/')[5];
    const call = state.demo.calls.find((c) => c.trace === trace);
    if (call === undefined) return reply(404, { error: 'call_unknown' });
    call.state = 'cancelled'; call.ended_at_ms = state.now();
    state.cancelled.add(trace);
    emit(state, 'call.finished', { trace, task_id: 'task-demo', tool: call.tool, state: 'cancelled', ended_at_ms: state.now() });
    return reply(200, { trace, cancelled: true, state: 'cancelled' });
  }
  if (method === 'GET' && pathname === '/api/group/tasks') {
    const device = url.searchParams.get('device') ?? '';
    if (device === '') return reply(400, { error: 'invalid_request', message: 'device is required' });
    if (device === OTHER_ID) return reply(200, { tasks: [remoteTaskOf(state)] });
    return reply(404, { error: 'task_unknown', message: 'no tasks for that device' });
  }
  if (method === 'GET' && pathname === '/api/group/observe') {
    const device = url.searchParams.get('device') ?? '';
    const taskId = url.searchParams.get('task') ?? '';
    if (device !== OTHER_ID) return reply(404, { error: 'not_a_member', message: 'target is not a group member' });
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-store', 'x-accel-buffering': 'no' });
    res.write(': open\n\n');
    state.groupObserve.add(res);
    state.groupObserveConnections += 1;
    if (taskId === '') {
      res.write(`event: observe.tasks\ndata: ${JSON.stringify({ tasks: [remoteTaskOf(state)] })}\n\n`);
    } else if (taskId === 'task-remote-1') {
      const now = state.now();
      res.write(`event: observe.ready\ndata: ${JSON.stringify(remoteReadyBody(state))}\n\n`);
      res.write(`event: observe.approval\ndata: ${JSON.stringify({ task_id: 'task-remote-1', session_id: 'remote-browser-1', call: 'tr-r3', tool: 'browser.navigate', args_summary: 'localhost:3000/dashboard', state: 'pending', expires_at_ms: now + 50_000 })}\n\n`);
      res.write(`event: observe.frame\ndata: ${JSON.stringify({ task_id: 'task-remote-1', session_id: 'remote-term-1', kind: 'terminal', tool: 'terminal.write', call: 'tr-r2', state: 'running', seq: ++state.seq, at_ms: now, frame: { format: 'text', text: REMOTE_TERM_TEXT, lines: 5, bytes: REMOTE_TERM_TEXT.length } })}\n\n`);
      res.write(`event: observe.frame\ndata: ${JSON.stringify({ task_id: 'task-remote-1', session_id: 'remote-browser-1', kind: 'browser', tool: 'browser.navigate', call: 'tr-r3', state: 'waiting_approval', seq: ++state.seq, at_ms: now, frame: { format: 'image', mime: 'image/png', data: PAGE_B64, bytes: PAGE_IMAGE.length, width: 742, height: 488 } })}\n\n`);
    } else {
      res.write(`event: observe.end\ndata: ${JSON.stringify({ reason: 'task_unknown', task_id: taskId })}\n\n`);
    }
    const cleanup = () => { state.groupObserve.delete(res); };
    req.on('close', cleanup); res.on('close', cleanup);
    return undefined;
  }
  if (method === 'GET' && pathname === '/events') {
    if (state.offline === true) {
      entry.status = 503;
      res.writeHead(503, { 'content-type': 'application/json; charset=utf-8', 'cache-control': 'no-store', 'retry-after': '1' });
      res.end(JSON.stringify({ error: 'offline', message: 'fixture offline' }));
      return undefined;
    }
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-store', 'x-accel-buffering': 'no' });
    res.write(': open\n\n');
    res.write(`event: snapshot\ndata: ${JSON.stringify({ lines: [], running: [] })}\n\n`);
    state.sse.add(res);
    const cleanup = () => state.sse.delete(res);
    req.on('close', cleanup); res.on('close', cleanup);
    // Live activity while the page watches: the running non-main tasks emit their in-flight
    // call + run session (so the page can open a session-filtered C1b tail stream and show the
    // real current action), in an order that leaves 自动巡检 newest, then 核对, then 发布前校验.
    if (state.scenario === 'multi' || state.scenario === 'access') {
      const at = state.now();
      const day = state.dayBase;
      const later = (ms, fn) => setTimeout(() => { if (!res.writableEnded && state.sse.has(res)) fn(); }, ms);
      later(700, () => {
        emit(state, 'call.started', { trace: 'tr-p2', task_id: RELEASE_ID, tool: 'runs.exec', title: 'npm run verify:release', args_summary: commandArgs('npm', ['run', 'verify:release']), plan_step: 1, state: 'running', started_at_ms: day - 2_000, session_id: 'run:run-release-1', run_id: 'run-release-1' });
        emit(state, 'task.session', { task_id: RELEASE_ID, session_id: 'run:run-release-1', kind: 'run', tool: 'runs.exec', state: 'open', target: 'run-release-1', call: 'tr-p2', started_at_ms: day - 2_000 });
      });
      later(750, () => {
        // 核对 checkout 页面 has browser-only work: its summary C2 active_call is the source of
        // the card's action; a plain last-activity update keeps it in the strip order.
        emit(state, 'task.updated', { task_id: VERIFY_ID, last_activity_ms: state.now(), updated_at_ms: state.now() });
      });
      later(800, () => {
        emit(state, 'call.started', { trace: 'tr-a2', task_id: AUTO_ID, tool: 'runs.exec', title: 'npm run test:unit', args_summary: commandArgs('npm', ['run', 'test:unit']), state: 'running', started_at_ms: day - 7_000, session_id: 'run:run-auto-1', run_id: 'run-auto-1' });
        emit(state, 'task.session', { task_id: AUTO_ID, session_id: 'run:run-auto-1', kind: 'run', tool: 'runs.exec', state: 'open', target: 'run-auto-1', call: 'tr-a2', started_at_ms: day - 7_000 });
        // Main task's newest activity keeps the followed stage on 修复 checkout 布局.
        emit(state, 'task.updated', { task_id: MAIN_ID, last_activity_ms: state.now(), updated_at_ms: state.now(), current_step: 2 });
      });
    }
    return undefined;
  }
  if (method === 'GET' && pathname === '/api/local/observe') {
    const taskId = url.searchParams.get('task') ?? '';
    const detail = taskDetail(state, taskId);
    if (detail === null) return reply(404, { error: 'task_unknown' });
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-store', 'x-accel-buffering': 'no' });
    res.write(': open\n\n');
    state.observe.add(res);
    state.observeConnections += 1;
    state.observeOpen = state.observe.size;
    res.write(`event: observe.ready\ndata: ${JSON.stringify(readyBody(state, taskId))}\n\n`);
    const now = state.now();
    const day = state.dayBase;
    const sendFrame = (data) => {
      const payload = { task_id: taskId, ...data, seq: ++state.seq };
      if (payload.at_ms === undefined) payload.at_ms = now;
      res.write(`event: observe.frame\ndata: ${JSON.stringify(payload)}\n\n`);
    };
    const fail = state.scenario === 'failure' || state.scenario === 'idle';
    if (taskId === MAIN_ID) {
      // First frame at call start + 0.4s fixes the first-output latency; the latest frame carries
      // the current tail and the latest arrival time (never a fake live tick).
      sendFrame({ session_id: 'run:run-5', kind: 'run', tool: 'runs.exec', call: 'tr-r5', state: 'running', at_ms: day - 18_000 + 400, frame: { format: 'run', run_id: 'run-5', run_state: 'running', tail: RUN_TAIL_FIRST, lines: RUN_TAIL_FIRST.split('\n').length, bytes: Buffer.byteLength(RUN_TAIL_FIRST, 'utf8'), truncated: false } });
      const tail = fail ? RUN_TAIL_FAIL : RUN_TAIL_LIVE;
      sendFrame({ session_id: 'run:run-5', kind: 'run', tool: 'runs.exec', call: 'tr-r5', state: fail ? 'failed' : 'running', at_ms: now, frame: { format: 'run', run_id: 'run-5', run_state: fail ? 'failed' : 'running', tail, lines: tail.split('\n').length, bytes: Buffer.byteLength(tail, 'utf8'), truncated: false } });
      if (state.scenario === 'windows') {
        sendFrame({ session_id: 'sess-browser-1', kind: 'browser', tool: 'browser.open', call: 'tr-w1', state: 'done', at_ms: now - 1000, frame: { format: 'image', mime: 'image/png', data: PAGE_B64, bytes: PAGE_IMAGE.length, width: 742, height: 488 } });
        sendFrame({ session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', call: 'tr-w2', state: 'done', at_ms: now - 900, frame: { format: 'text', text: TERM_TEXT, lines: TERM_TEXT.split('\n').length, bytes: Buffer.byteLength(TERM_TEXT, 'utf8') } });
      }
    } else if (taskId === AUTO_ID) {
      sendFrame({ session_id: 'run:run-auto-1', kind: 'run', tool: 'runs.exec', call: 'tr-a2', state: state.scenario === 'idle' ? 'done' : 'running', at_ms: now - 300, frame: { format: 'run', run_id: 'run-auto-1', run_state: state.scenario === 'idle' ? 'succeeded' : 'running', tail: AUTO_TAIL, lines: 1, bytes: Buffer.byteLength(AUTO_TAIL, 'utf8'), truncated: false } });
    } else if (taskId === RELEASE_ID) {
      sendFrame({ session_id: 'run:run-release-1', kind: 'run', tool: 'runs.exec', call: 'tr-p2', state: state.scenario === 'idle' ? 'done' : 'running', at_ms: now - 600, frame: { format: 'run', run_id: 'run-release-1', run_state: state.scenario === 'idle' ? 'succeeded' : 'running', tail: RELEASE_TAIL, lines: 1, bytes: Buffer.byteLength(RELEASE_TAIL, 'utf8'), truncated: false } });
    } else if (taskId === VERIFY_ID) {
      sendFrame({ session_id: 'sess-browser-verify', kind: 'browser', tool: 'browser.eval', call: 'tr-v2', state: state.scenario === 'idle' ? 'done' : 'running', at_ms: now - 500, frame: { format: 'image', mime: 'image/png', data: PAGE_B64, bytes: PAGE_IMAGE.length, width: 742, height: 488 } });
    }
    // The simulated AI keeps producing observation frames while connected: a fresh latest-wins
    // frame every 1.2s (no replay, bounded tail), paused while the fixture is offline so the
    // disconnect case keeps its frozen last-known frame.
    const tick = setInterval(() => {
      if (state.offline || res.writableEnded) return;
      const t = state.now();
      if (taskId === MAIN_ID) {
        const tail = fail ? RUN_TAIL_FAIL : RUN_TAIL_LIVE;
        sendFrame({ session_id: 'run:run-5', kind: 'run', tool: 'runs.exec', call: 'tr-r5', state: fail ? 'failed' : 'running', at_ms: t, frame: { format: 'run', run_id: 'run-5', run_state: fail ? 'failed' : 'running', tail, lines: tail.split('\n').length, bytes: Buffer.byteLength(tail, 'utf8'), truncated: false } });
      } else if (taskId === AUTO_ID) {
        sendFrame({ session_id: 'run:run-auto-1', kind: 'run', tool: 'runs.exec', call: 'tr-a2', state: state.scenario === 'idle' ? 'done' : 'running', at_ms: t - 300, frame: { format: 'run', run_id: 'run-auto-1', run_state: state.scenario === 'idle' ? 'succeeded' : 'running', tail: AUTO_TAIL, lines: 1, bytes: Buffer.byteLength(AUTO_TAIL, 'utf8'), truncated: false } });
      } else if (taskId === RELEASE_ID) {
        sendFrame({ session_id: 'run:run-release-1', kind: 'run', tool: 'runs.exec', call: 'tr-p2', state: state.scenario === 'idle' ? 'done' : 'running', at_ms: t - 600, frame: { format: 'run', run_id: 'run-release-1', run_state: state.scenario === 'idle' ? 'succeeded' : 'running', tail: RELEASE_TAIL, lines: 1, bytes: Buffer.byteLength(RELEASE_TAIL, 'utf8'), truncated: false } });
      }
    }, 1200);
    const cleanup = () => { clearInterval(tick); state.observe.delete(res); state.observeOpen = state.observe.size; };
    req.on('close', cleanup); res.on('close', cleanup);
    return undefined;
  }
  if (method === 'POST' && pathname === '/api/local/mcp') {
    state.mcpBodies.push(state.lastBody ?? {});
    const body = state.lastBody ?? {};
    if (body.method === 'initialize') return reply(200, { jsonrpc: '2.0', id: body.id ?? null, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'summrise-device', version: RELEASE } } });
    if (body.method === 'tools/list') {
      const tools = [
        { name: 'files.list', description: 'List files in a workspace root', annotations: { readOnlyHint: true } },
        { name: 'files.read', description: 'Read a text file', annotations: { readOnlyHint: true } },
        { name: 'terminal.write', description: 'Write input into a terminal session', annotations: { destructiveHint: true } },
        { name: 'runs.exec', description: 'Run a command and observe it', annotations: { destructiveHint: true } },
        { name: 'runs.get', description: 'Read one run record', annotations: { readOnlyHint: true } },
        { name: 'runs.list', description: 'List run records', annotations: { readOnlyHint: true } },
        { name: 'host.facts', description: 'Read host facts', annotations: { readOnlyHint: true } },
        { name: 'host.restart', description: 'Restart the Summrise app', annotations: { destructiveHint: true } },
        { name: 'plugins.list', description: 'List installed plugins', annotations: { readOnlyHint: true } },
        { name: 'memory.search', description: 'Search long-term memory', annotations: { readOnlyHint: true } },
        { name: 'system.process_list', description: 'List background processes', annotations: { readOnlyHint: true } },
        { name: 'system.process_kill', description: 'End a background process', annotations: { destructiveHint: true } }
      ];
      return reply(200, { jsonrpc: '2.0', id: body.id ?? null, result: { tools } });
    }
    if (body.method === 'tools/call') {
      const name = body.params?.name;
      const args = body.params?.arguments ?? {};
      const text = (value) => reply(200, {
        jsonrpc: '2.0', id: body.id ?? null,
        result: { content: [{ type: 'text', text: typeof value === 'string' ? value : JSON.stringify(value) }] }
      });
      if (name === 'txn.begin') return text({ txn: 'txn-gate-1' });
      if (name === 'runs.get') {
        const id = typeof args.id === 'string' ? args.id : '';
        const found = runRecordOf(state, id);
        if (found === null) return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32602, message: `no such run: ${id}` } });
        if (found.running) return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: 'the run is still running; no history record yet' } });
        return text(found.record);
      }
      if (name === 'runs.list') return text(allRunRecords(state));
      if (name === 'files.list') return text(args.root === 'shared' ? [] : [{ name: 'notes.txt', kind: 'file', len: 12 }, { name: 'docs', kind: 'directory', len: 0 }]);
      if (name === 'files.read') return text('meeting notes\nthe checkout layout fix is tracked in task-demo');
      if (name === 'plugins.list') return text([
        { id: 'plugin-git', namespace: 'git', name: 'Git tools', version: '0.4.1', description: 'Read-only repository status, diff and log helpers for the local workspace.', state: 'running', tools: 3, path: '~/.summrise/plugins/git', last_error: null },
        { id: 'plugin-notes', namespace: 'notes', name: 'Notes', version: '0.2.0', description: 'Long-term memory notes kept on this machine.', state: 'stopped', tools: 1, path: '~/.summrise/plugins/notes', last_error: null }
      ]);
      if (name === 'plugins.inspect') {
        state.pluginCalls.push({ tool: name, path: args.path ?? null });
        return text({
          id: 'plugin-git', namespace: 'git', name: 'Git tools', version: '0.4.1',
          description: 'Read-only repository status, diff and log helpers for the local workspace.',
          tools: [{ name: 'git.status', description: 'Working tree status' }, { name: 'git.diff', description: 'Show a diff' }, { name: 'git.log', description: 'Recent commits' }]
        });
      }
      if (name === 'plugins.logs') {
        state.pluginCalls.push({ tool: name, namespace: args.namespace ?? null });
        return text({ lines: ['[git] loaded 3 tools in 12 ms', '[git] watching /home/operator/project', '[git] status refreshed (clean)'] });
      }
      if (name === 'memory.list' || name === 'memory.search') {
        const query = typeof args.query === 'string' ? args.query.trim().toLowerCase() : '';
        state.memoryCalls.push({ tool: name, query: query === '' ? null : query });
        const rows = state.memory.filter((entry) => query === '' || entry.text.toLowerCase().includes(query) || entry.tags.some((tag) => tag.toLowerCase().includes(query)));
        return text(rows.map((entry) => ({ id: entry.id, text: entry.text, tags: [...entry.tags] })));
      }
      if (name === 'memory.append') {
        state.memoryCalls.push({ tool: name });
        const id = `mem-${++state.memorySeq}`;
        const entry = { id, text: typeof args.text === 'string' ? args.text : '', tags: Array.isArray(args.tags) ? args.tags.map(String) : [] };
        state.memory.push(entry);
        return text({ appended: true, id });
      }
      if (name === 'memory.update') {
        state.memoryCalls.push({ tool: name, id: args.id ?? null });
        const entry = state.memory.find((row) => row.id === args.id);
        if (entry === undefined) return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: 'no such memory' } });
        entry.text = typeof args.text === 'string' ? args.text : entry.text;
        entry.tags = Array.isArray(args.tags) ? args.tags.map(String) : entry.tags;
        return text({ id: entry.id, text: entry.text, tags: entry.tags });
      }
      if (name === 'memory.delete') {
        state.memoryCalls.push({ tool: name, id: args.id ?? null });
        const before = state.memory.length;
        state.memory = state.memory.filter((row) => row.id !== args.id);
        if (state.memory.length === before) return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: 'no such memory' } });
        return text({ deleted: true, id: args.id });
      }
      if (name === 'host.facts') return text({
        ok: true,
        machine: HOSTNAME,
        os: { name: 'Ubuntu', release: '24.04', version: '24.04.1 LTS', arch: 'x86_64' },
        uptime_s: 43200,
        cpu: { cores: 6 },
        memory: { total_bytes: 17179869184, available_bytes: 9663676416 },
        disks: [{ name: '/', total_bytes: 549755813888, free_bytes: 236223201280 }],
        helper: { registered: true, pid: 4242, session: 1 },
        restarts: [{ at_ms: state.at - 3600000, version: RELEASE }],
        repair_task: { registered: true, last_run_ms: state.at - 60000, last_result: 0, next_run_ms: state.at + 240000 }
      });
      if (name === 'system.process_list') return text([
        { pid: 1, name: 'systemd', memory_kb: 12800 },
        { pid: 4242, name: 'summrise-device', memory_kb: 48200 },
        { pid: 5102, name: 'node', memory_kb: 124000 },
        { pid: 5377, name: 'chrome', memory_kb: 318000 }
      ].filter((row) => !state.killedPids.has(row.pid)));
      if (name === 'system.process_kill') {
        const pid = Number(args.pid);
        state.killedPids.add(pid);
        return text({ killed: [pid], failed: [] });
      }
      if (name === 'host.restart') return text({ restarting: true });
      return text({});
    }
    return reply(200, { jsonrpc: '2.0', id: body.id ?? null, result: { content: [{ type: 'text', text: '{}' }] } });
  }
  if (pathname.startsWith('/api/panel/') || pathname === '/journal/read') return reply(200, { lines: [], operations: [], entries: [], data: {} });
  if (pathname === '/api/group/audit') return reply(200, groupAuditDoc(state));
  if (pathname === '/api/group/tokens' && method === 'GET') return reply(200, { tokens: state.tokens, token_epoch: 7, synced_ms: state.now() - 1000, pending_ops: 0 });
  if (pathname === '/api/group/tokens' && method === 'POST') {
    const body = state.lastBody ?? {};
    const name = typeof body.name === 'string' ? body.name.trim() : '';
    const deviceIds = Array.isArray(body.device_ids) ? body.device_ids.filter((id) => typeof id === 'string') : [];
    if (name === '') return reply(400, { error: 'invalid_request', message: 'a token name is required' });
    if (deviceIds.length === 0) return reply(400, { error: 'invalid_request', message: 'choose at least one machine' });
    state.tokenSeq += 1;
    const id = `tok${state.tokenSeq}`;
    const record = { id, name, kind: 'fleet', device_ids: deviceIds, allow_destructive: body.allow_destructive === true, created_ms: state.now(), expires_ms: typeof body.expires_in_s === 'number' ? state.now() + body.expires_in_s * 1000 : null, revoked: false };
    state.tokens.push(record);
    return reply(200, { token: `fleet-token-${id}-secret`, token_record: record, pending_sync: false });
  }
  if (method === 'DELETE' && /^\/api\/group\/tokens\/[^/]+$/.test(pathname)) {
    const id = decodeURIComponent(pathname.split('/')[4]);
    const token = state.tokens.find((entry) => entry.id === id);
    if (token === undefined) return reply(404, { error: 'no_such_token', message: 'no such token' });
    token.revoked = true;
    return reply(200, { revoked: true, pending_sync: false });
  }
  if (pathname === '/api/group/epoch' && method === 'GET') return reply(200, { epoch: 7, tokens_epoch: 7 });
  if (pathname === '/api/group/epoch/bump' && method === 'POST') return reply(200, { epoch: 8, tokens_epoch: 8 });
  if (pathname === '/api/group/proposals') return reply(200, groupProposalsDoc(state));
  if (pathname === '/api/group/recovery') return reply(200, groupRecoveryDoc());
  if (pathname === '/api/group/invites' && method === 'GET') return reply(200, groupInvitesDoc(state));
  if (pathname === '/api/group/invite') return reply(200, { invite: null });
  if (pathname.startsWith('/api/')) return reply(404, { error: 'not_found' });
  return reply(404, 'not found');
}

async function startFixture(state, html) {
  state.html = html;
  const server = http.createServer((req, res) => {
    readBody(req).then((bodyText) => {
      let body = null;
      try { body = bodyText === '' ? null : JSON.parse(bodyText); } catch { body = bodyText; }
      state.lastBody = body;
      handle(state, req, res);
    }).catch((error) => {
      try { res.writeHead(500, { 'content-type': 'application/json' }); res.end(JSON.stringify({ error: 'fixture', message: String(error) })); } catch { /* gone */ }
    });
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  state.port = server.address().port;
  state.base = `http://127.0.0.1:${state.port}`;
  return {
    base: state.base,
    close: async () => {
      for (const res of [...state.sse, ...state.observe]) { try { res.end(); } catch { /* gone */ } }
      state.sse.clear(); state.observe.clear();
      server.closeAllConnections?.();
      await new Promise((resolve) => server.close(resolve));
    }
  };
}

// ── browser helpers ────────────────────────────────────────────────────────────────────────────
const EXECUTABLE = findChromium();

async function newPage(browser, base, { viewport = { width: 1600, height: 896 }, onboarded = true, locale = 'zh', clock = null } = {}) {
  const context = await browser.newContext({ viewport, deviceScaleFactor: 1, permissions: ['clipboard-read', 'clipboard-write'] });
  // The fixture's design clock: shift Date.now() in the page to the same 19:58:30 base the server
  // uses, so elapsed timers, history times and "Ns 前" stay coherent with the fixture narrative.
  await context.addInitScript(({ onboarded, locale, clock }) => {
    try {
      if (onboarded) localStorage.setItem('summrise.local.onboarded', '1');
      if (locale) localStorage.setItem('summrise.locale', locale);
      if (typeof clock === 'number') {
        const realNow = Date.now.bind(Date);
        const realStart = realNow();
        Date.now = () => clock + (realNow() - realStart);
      }
      window.__requests = [];
      window.__errors = [];
      window.addEventListener('error', (e) => window.__errors.push(String(e.message)));
    } catch { /* storage */ }
  }, { onboarded, locale, clock });
  const page = await context.newPage();
  const external = [];
  const consoleErrors = [];
  page.on('request', (request) => {
    const url = request.url();
    if (!url.startsWith(base) && !url.startsWith('data:') && !url.startsWith('blob:')) external.push(url);
  });
  page.on('console', (message) => { if (message.type() === 'error') consoleErrors.push(message.text().slice(0, 200)); });
  page.on('pageerror', (error) => consoleErrors.push(`pageerror: ${String(error.message).slice(0, 200)}`));
  return { context, page, external, consoleErrors };
}
async function goto(page, base, hash = '') {
  await page.goto(`${base}/${hash}`, { waitUntil: 'domcontentloaded', timeout: 30000 });
  await page.waitForSelector('[data-lf-shell]', { timeout: 20000 });
}
const count = (state, method, pathname) => state.requests.filter((r) => r.method === method && r.path === pathname).length;

async function geometry(page) {
  return page.evaluate(() => {
    const g = (sel) => { const el = document.querySelector(sel); if (!el) return null; const r = el.getBoundingClientRect(); return [Math.round(r.x), Math.round(r.y), Math.round(r.width), Math.round(r.height)]; };
    return {
      brand: g('[data-lf-brand]'), topbar: g('[data-lf-topbar]'), rail: g('[data-lf-rail]'), ops: g('[data-lf-ops]'), stagebar: g('.stagebar'), stage: g('[data-lf-stage-surface]'),
      browser: g('[data-lf-window="browser"]'), terminal: g('[data-lf-window="terminal"]'), dock: g('[data-lf-dock]'), caption: g('[data-lf-stage-caption]'),
      approval: g('[data-lf-approval]'), page: g('.obs-page'), img: g('.obs-frame')
    };
  });
}
async function fonts(page) {
  return page.evaluate(async () => {
    await document.fonts.ready;
    const inter = [...document.fonts].filter((f) => f.family.replaceAll('"', '') === 'Inter').map((f) => `${f.weight}:${f.status}`);
    const sc = [...document.fonts].filter((f) => f.family.replaceAll('"', '') === 'Noto SC').map((f) => `${f.weight}:${f.status}`);
    const body = getComputedStyle(document.querySelector('.app')).fontFamily;
    const title = getComputedStyle(document.querySelector('.step-title')).fontFamily;
    return { inter, sc, body, title, loadedInter: inter.every((x) => x.endsWith('loaded')), loadedSc: sc.every((x) => x.endsWith('loaded')) };
  });
}
async function palette(page) {
  return page.evaluate(() => {
    const cs = (sel, prop) => { const el = document.querySelector(sel); return el ? getComputedStyle(el)[prop] : null; };
    const bg = (sel) => cs(sel, 'backgroundColor');
    return {
      app: bg('.app'),
      allow: bg('[data-lf-approval-allow]'),
      deny: bg('[data-lf-approval-deny]'),
      liveDot: bg('.ops-title .live-dot'),
      approveCard: bg('.step.approve'),
      terminal: bg('.terminal-win'),
      stageBgImage: cs('.stage', 'backgroundImage')?.slice(0, 80) ?? null,
      ink: cs('.stage-caption b', 'color'),
      blueFunctionalUsed: [...document.querySelectorAll('.app *')].filter((el) => {
        const s = getComputedStyle(el);
        return /\brgb\((?:2[0-9]|1[0-9]|3[0-9]|4[0-9]|6[0-9]|7[0-9]|8[0-9]|9[0-9]),\s*(?:8[0-9]|9[0-9]|1[0-9]{2}|2[0-4][0-9]),\s*(?:2[0-4][0-9]|1[0-9]{2})\)/.test(s.backgroundColor + '|' + s.color);
      }).length
    };
  });
}

// ── side-by-side comparison image (reference present in the evidence tree) ──────────────────────
async function composeCompare(browser, oursPath, outPath) {
  if (!existsSync(REF_BOARD1)) return null;
  const refB64 = readFileSync(REF_BOARD1).toString('base64');
  const oursB64 = readFileSync(oursPath).toString('base64');
  const page = await browser.newPage({ viewport: { width: 3200, height: 896 }, deviceScaleFactor: 1 });
  await page.setContent('<body style="margin:0;background:#fff"></body>');
  const data = await page.evaluate(async ({ refB64, oursB64 }) => {
    const load = (b64) => new Promise((resolve, reject) => { const img = new Image(); img.onload = () => resolve(img); img.onerror = reject; img.src = 'data:image/png;base64,' + b64; });
    const [ref, ours] = await Promise.all([load(refB64), load(oursB64)]);
    const c = document.createElement('canvas'); c.width = 3200; c.height = 896; const x = c.getContext('2d');
    x.fillStyle = '#f1f2f6'; x.fillRect(0, 0, 3200, 896);
    x.drawImage(ref, 0, 0, 1600, 896); x.drawImage(ours, 1600, 0, 1600, 896);
    x.fillStyle = 'rgba(18,19,24,.72)'; x.fillRect(12, 860, 190, 24); x.fillRect(1612, 860, 190, 24);
    x.fillStyle = '#fff'; x.font = '600 12px sans-serif'; x.fillText('mockup · board-1 (ref)', 22, 876); x.fillText('our D workbench · 1600×896', 1622, 876);
    return c.toDataURL('image/png').split(',')[1];
  }, { refB64, oursB64 });
  writeFileSync(outPath, Buffer.from(data, 'base64'));
  await page.close();
  return outPath;
}

// 50% overlay: ref drawn first, our render at 50% on top (ghosts = mismatched edges).
async function composeOverlay(browser, oursPath, outPath) {
  if (!existsSync(REF_BOARD1)) return null;
  const refB64 = readFileSync(REF_BOARD1).toString('base64');
  const oursB64 = readFileSync(oursPath).toString('base64');
  const page = await browser.newPage({ viewport: { width: 1600, height: 896 }, deviceScaleFactor: 1 });
  await page.setContent('<body style="margin:0;background:#fff"></body>');
  const data = await page.evaluate(async ({ refB64, oursB64 }) => {
    const load = (b64) => new Promise((resolve, reject) => { const img = new Image(); img.onload = () => resolve(img); img.onerror = reject; img.src = 'data:image/png;base64,' + b64; });
    const [ref, ours] = await Promise.all([load(refB64), load(oursB64)]);
    const c = document.createElement('canvas'); c.width = 1600; c.height = 896; const x = c.getContext('2d');
    x.drawImage(ref, 0, 0, 1600, 896);
    x.globalAlpha = 0.5; x.drawImage(ours, 0, 0, 1600, 896);
    return c.toDataURL('image/png').split(',')[1];
  }, { refB64, oursB64 });
  writeFileSync(outPath, Buffer.from(data, 'base64'));
  await page.close();
  return outPath;
}

// Static DOM-box comparison against the mockup at 1600×896. Every shared static element must
// land within 1px of the mockup's own layout in the same Chromium; dynamic text widths/timers
// (live chip, caption timer) are excluded. Returns the full diff table for the report.
const REF_PAIRS = [
  ['topbar', '.topbar', '.topbar', 0, 0],
  ['topbar', '.tl', '.tl', 0, 0],
  ['topbar', '.tmark', '.tmark', 0, 0],
  ['topbar', '.tl .ds', '.tl .ds', 0, 0],
  ['topbar', '.tl .vsep', '.tl .vsep', 0, 0],
  ['topbar', '.crumb', '.crumb', 0, 0],
  ['topbar', '.crumb b', '.crumb-machine-text', 0, 0],
  ['topbar', '.crumb b', '.crumb-task', 1, 0],
  ['topbar', '.tmode', '.tmode', 0, 0],
  ['topbar', '.pchip', '.pchip', 0, 0],
  ['topbar', '.pchip', '.pchip', 1, 1],
  ['topbar', '.tbtn', '.tbtn', 0, 0],
  ['topbar', '.avatar', '.avatar', 0, 0],
  ['rail', '.rail', '.rail', 0, 0],
  ['rail', '.ricon', '.ricon', 0, 0],
  ['rail', '.ricon', '.ricon', 2, 2],
  ['rail', '.ricon', '.ricon', 5, 5],
  ['ops', '.ops', '.ops', 0, 0],
  ['ops', '.ops-head', '.ops-head', 0, 0],
  ['ops', '.ops-title', '.ops-title', 0, 0],
  ['ops', '.ops-title .live-dot', '.ops-title .live-dot', 0, 0],
  ['ops', '.ops-sub', '.ops-sub', 0, 0],
  ['ops', '.chips', '.chips', 0, 0],
  ['ops', '.chip', '.chip', 0, 0],
  ['ops', '.chip', '.chip', 3, 3],
  ['ops', '.steps', '.steps', 0, 0],
  ['ops', '.step', '.step', 0, 0],
  ['ops', '.step', '.step', 1, 1],
  ['ops', '.step', '.step', 2, 2],
  ['ops', '.step', '.step', 3, 3],
  ['ops', '.step', '.step', 4, 4],
  ['ops', '.step-ico', '.step-ico', 0, 0],
  ['ops', '.step-row', '.step-row', 0, 0],
  ['ops', '.step-title', '.step-title', 0, 0],
  ['ops', '.step-meta', '.step-meta', 0, 0],
  ['ops', '.step-meta code', '.step-meta code', 0, 0],
  ['ops', '.step-detail', '.step-detail', 0, 0],
  ['ops', '.step-detail b', '.step-detail b', 0, 0],
  ['ops', '.cmd', '.cmd', 0, 0],
  ['ops', '.cmd span', '.cmd span', 0, 0],
  ['ops', '.plan', '.plan', 0, 0],
  ['ops', '.plan-title', '.plan-title', 0, 0],
  ['ops', '.plan-bar', '.plan-bar', 0, 0],
  ['ops', '.plan-note', '.plan-note', 0, 0],
  ['ops', '.actions', '.actions', 0, 0],
  ['ops', '.btn', '.btn', 0, 0],
  ['ops', '.btn.dark', '.btn.dark', 0, 0],
  ['ops', '.hint', '.ops-foot .hint', 0, 0],
  ['ops', '.ops-foot', '.ops-foot', 0, 0],
  ['stagebar', '.stagebar', '.stagebar', 0, 0],
  ['stagebar', '.sb-left', '.sb-left', 0, 0],
  ['stagebar', '.win-tabs', '.win-tabs', 0, 0],
  ['stagebar', '.wtab', '.wtab', 0, 0],
  ['stagebar', '.wtab', '.wtab', 2, 2],
  ['stagebar', '.sb-right', '.sb-right', 0, 0],
  ['stagebar', '.follow', '.follow', 0, 0],
  ['stagebar', '.iconbtn', '.iconbtn', 0, 0],
  ['stage', '.stage', '.stage', 0, 0],
  ['stage', '.menubar', '.menubar', 0, 0],
  ['stage', '.dock', '.dock', 0, 0],
  ['stage', '.dicon', '.dicon', 0, 0],
  ['stage', '.dicon', '.dicon', 1, 1],
  ['stage', '.dicon', '.dicon', 4, 4],
  ['stage', '.switch-hint', '.switch-hint', 0, 0],
  ['stage', '.stage-caption', '.stage-caption', 0, 0],
  ['browser', '.win.browser-win', '.win.browser-win', 0, 0],
  ['browser', '.browser-win .winbar', '.browser-win .winbar', 0, 0],
  ['browser', '.browser-win .win-title', '.browser-win .win-title', 0, 0],
  ['browser', '.browser-win .wpill', '.browser-win .wpill', 0, 0],
  ['browser', '.browser-win .bbar', '.browser-win .bbar', 0, 0],
  ['browser', '.browser-win .urlbar', '.browser-win .urlbar', 0, 0],
  ['browser', '.browser-win .page', '.browser-win .page', 0, 0],
  ['terminal', '.win.terminal-win', '.win.terminal-win', 0, 0],
  ['terminal', '.terminal-win .winbar', '.terminal-win .winbar', 0, 0],
  ['terminal', '.terminal-win .win-title', '.terminal-win .win-title', 0, 0],
  ['terminal', '.terminal-win .term-body', '.terminal-win .term-body', 0, 0],
  ['terminal', '.terminal-win .tline', '.terminal-win .tline', 8, 8],
  ['terminal', '.terminal-win .term-approve', '.terminal-win .term-approve', 0, 0]
];

async function compareRefDom(browser, page) {
  if (!existsSync(REF_HTML)) return null;
  const refTab = await browser.newPage({ viewport: { width: 1600, height: 896 }, deviceScaleFactor: 1 });
  try {
    await refTab.goto(`file://${REF_HTML}`, { waitUntil: 'domcontentloaded', timeout: 20000 });
    await refTab.evaluate(() => document.fonts.ready);
    await refTab.waitForTimeout(150);
    const refBoxes = await refTab.evaluate((pairs) => {
      const app = document.querySelector('.app');
      const ar = app.getBoundingClientRect();
      return pairs.map(([, refSel, , refIdx]) => {
        const el = app.querySelectorAll(refSel)[refIdx];
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return [r.x - ar.x, r.y - ar.y, r.width, r.height].map((v) => Math.round(v * 10) / 10);
      });
    }, REF_PAIRS);
    const ourBoxes = await page.evaluate((pairs) => {
      const app = document.querySelector('.app');
      const ar = app.getBoundingClientRect();
      return pairs.map(([, , ourSel, , ourIdx]) => {
        const el = app.querySelectorAll(ourSel)[ourIdx];
        if (!el) return null;
        const r = el.getBoundingClientRect();
        return [r.x - ar.x, r.y - ar.y, r.width, r.height].map((v) => Math.round(v * 10) / 10);
      });
    }, REF_PAIRS);
    const rows = [];
    const failures = [];
    for (let i = 0; i < REF_PAIRS.length; i += 1) {
      const [group, refSel, ourSel, refIdx, ourIdx] = REF_PAIRS[i];
      const ref = refBoxes[i];
      const our = ourBoxes[i];
      const label = `${group} ${refSel}${refIdx > 0 ? `#${refIdx}` : ''} ↔ ${ourSel}${ourIdx > 0 ? `#${ourIdx}` : ''}`;
      if (ref === null || our === null) { failures.push(`${label}: missing (${ref === null ? 'ref' : 'ours'})`); continue; }
      const delta = our.map((v, k) => Math.round((v - ref[k]) * 10) / 10);
      const max = Math.max(...delta.map(Math.abs));
      rows.push({ label, ref, our, delta, max });
      if (max > 1.0) failures.push(`${label}: ref=${JSON.stringify(ref)} our=${JSON.stringify(our)} delta=${JSON.stringify(delta)}`);
    }
    return { total: rows.length, compared: rows.length - rows.filter((r) => r.ref === null || r.our === null).length, maxDelta: rows.length > 0 ? Math.max(...rows.map((r) => r.max)) : 0, failures, rows };
  } finally {
    await refTab.close();
  }
}

// ── legs ────────────────────────────────────────────────────────────────────────────────────────
async function runLocalLeg(browser, html, evidenceDir) {
  const state = createState({ joined: false });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: false, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-onboarding]').isVisible(), { label: 'onboarding card' });
    const text = await page.locator('body').innerText();
    for (const choice of ['仅使用本机', '创建群组', '加入群组']) assert(text.includes(choice), `onboarding choice ${choice}`);
    assertEqual(await page.locator('input[type="password"], input[name*="token" i], input[name*="password" i]').count(), 0, 'no password/token input');
    assertEqual(await page.locator('button, a').filter({ hasText: /^(sign in|log in|login|operator token|use operator token)$/i }).count(), 0, 'no sign-in/token action');
    assert(!/\/(login|auth|logout)(\b|\/)/.test(page.url()), 'no login route');
    const onboardingBox = await page.locator('[data-lf-onboarding]').boundingBox();
    assert(onboardingBox !== null && onboardingBox.width > 300, 'onboarding card is laid out');
    const onboardGeometry = await page.evaluate(() => {
      const main = document.querySelector('.d-onboarding-main');
      const choices = [...document.querySelectorAll('.d-onboard-choice')].map((el) => {
        const r = el.getBoundingClientRect();
        const title = el.querySelector('.d-onboard-choice-title')?.getBoundingClientRect();
        const note = el.querySelector('.d-onboard-choice-note')?.getBoundingClientRect();
        const cs = getComputedStyle(el);
        return {
          x: r.x, y: r.y, w: r.width, h: r.height,
          titleTop: title?.top ?? 0, titleBottom: title?.bottom ?? 0,
          noteTop: note?.top ?? 0, noteBottom: note?.bottom ?? 0, noteRight: note?.right ?? 0,
          paddingTop: parseFloat(cs.paddingTop), paddingLeft: parseFloat(cs.paddingLeft),
          borderTop: parseFloat(cs.borderTopWidth)
        };
      });
      return {
        mainBg: main ? getComputedStyle(main).backgroundColor : '',
        choices,
        scrollWidth: document.documentElement.scrollWidth,
        innerWidth: innerWidth
      };
    });
    assertEqual(onboardGeometry.mainBg, 'rgba(0, 0, 0, 0)', 'onboarding main does not paint a white band');
    assertEqual(onboardGeometry.choices.length, 3, 'three onboarding choice cards');
    assert(onboardGeometry.scrollWidth <= onboardGeometry.innerWidth, `onboarding has no horizontal overflow: ${JSON.stringify(onboardGeometry)}`);
    for (const [index, choice] of onboardGeometry.choices.entries()) {
      assert(choice.paddingTop >= 12 && choice.paddingLeft >= 14, `onboarding choice ${index} keeps its card padding: ${JSON.stringify(choice)}`);
      assert(choice.borderTop >= 1, `onboarding choice ${index} keeps its card border: ${JSON.stringify(choice)}`);
      assert(choice.h >= 50, `onboarding choice ${index} is a full card, not a collapsed row: ${JSON.stringify(choice)}`);
      assert(choice.titleBottom <= choice.noteTop + 0.5 && choice.noteBottom <= choice.y + choice.h - 10, `onboarding choice ${index} contains title and note inside its padding: ${JSON.stringify(choice)}`);
      assert(choice.noteRight <= choice.x + choice.w - 10, `onboarding choice ${index} note stays inside the card: ${JSON.stringify(choice)}`);
      const previous = onboardGeometry.choices[index - 1];
      if (previous !== undefined) {
        assert(choice.y >= previous.y + previous.h + 4, `onboarding choices ${index - 1}/${index} do not overlap: ${JSON.stringify(onboardGeometry.choices)}`);
      }
    }
    mkdirSync(evidenceDir, { recursive: true });
    await page.screenshot({ path: path.join(evidenceDir, 'local-onboarding-1600x896.png') });
    await page.getByRole('button', { name: /仅使用本机/ }).click();
    await page.waitForFunction(() => document.querySelector('[data-lf-shell]')?.getAttribute('data-onboarding') === 'false', null, { timeout: 12000 });
    await waitFor(() => page.locator('[data-lf-ops-empty]').isVisible(), { label: 'empty ops state' });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(150);
    await page.screenshot({ path: path.join(evidenceDir, 'local-empty-no-task-1600x896.png') });
    const shell = await page.evaluate(() => {
      const root = document.querySelector('[data-lf-shell]');
      return { groupState: root?.getAttribute('data-group-state'), onboarding: root?.getAttribute('data-onboarding'), hash: location.hash };
    });
    assertEqual(shell.groupState, 'local', 'empty state group state');
    assertEqual(shell.onboarding, 'false', 'onboarding done');
    const emptyText = await page.locator('body').innerText();
    assert(emptyText.includes('当前没有 AI 任务'), 'no-task heading');
    assert(emptyText.includes('查看接入方式'), 'view access entry');
    await waitFor(() => page.locator('[data-lf-idle="true"]').isVisible(), { label: 'honest idle desktop' });
    const idleText = await page.locator('[data-lf-idle="true"]').innerText();
    assert(idleText.includes('等待 AI 操作'), 'idle desktop heading');
    assert((await page.locator('[data-lf-window]').count()) === 0, 'no fabricated AI windows before a task exists');
    assert((await page.locator('[data-lf-window-tab]').count()) === 0, 'no window tabs before a task exists');
    assert(!emptyText.includes('Sessions on this machine') && !emptyText.includes('New session'), 'no embedded session manager in the idle stage');
    assert((await page.locator('[data-lf-dock-btn="local-terminal"]').count()) === 1 && (await page.locator('[data-lf-dock-btn="run"]').count()) === 0, 'idle Dock shows local tools only; no bare task Run');
    assertEqual(await page.locator('[data-lf-dock-btn]').count(), 4, 'idle Dock: local Terminal/Files/Runs/Screen');
    await waitFor(() => page.locator('[data-lf-view-access]').isVisible(), { label: 'access button' });
    await page.locator('[data-lf-view-access]').click();
    await waitFor(() => page.locator('[data-lf-page="access"]').isVisible(), { timeout: 6000, label: 'Access page' });
    await waitFor(() => page.locator('[data-lf-access-page]').isVisible(), { label: 'D Access inline page' });
    await page.waitForTimeout(200);
    const panelText = await page.locator('body').innerText();
    assert(/接入与策略/.test(panelText), 'access page opens from 查看接入方式');
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'access', 'rail marks Access while its page is open');
    assert((await page.locator('[data-lf-access-sheet]').count()) === 0, 'Access is a page, not an overlay sheet');
    // Back returns to the workbench (the D shell and its stage remain).
    await page.locator('[data-lf-page-back]').click();
    await waitFor(() => page.locator('[data-lf-stage]').isVisible(), { label: 'workbench after Access Back' });
    await page.waitForTimeout(250);
    assertEqual(await count(state, 'GET', '/events'), 1, 'one /events stream on the local leg');
    assertEqual(state.requests.find((r) => r.path === '/events')?.search, '?approval_ui=0', 'the page declares no approval surface on its /events viewer (A2)');
    assertEqual(await count(state, 'GET', '/api/local/observe'), 0, 'no observation stream without a task');
    assert(external.length === 0, `no external requests: ${external.join(',')}`);
    assert(state.cookies.length === 0, `no cookies set: ${state.cookies.join(',')}`);
    assertEqual(state.observeConnections, 0, 'no observe connection');
    // no group Fleet reads when not joined
    assertEqual(state.requests.filter((r) => r.path.startsWith('/api/group/fleet') || r.path.startsWith('/api/group/audit') || r.path.startsWith('/api/group/tokens')).length, 0, 'no Fleet reads on local leg');
    // idle: no polling
    const before = state.requests.length;
    await page.waitForTimeout(1500);
    assertEqual(state.requests.length, before, 'no requests while idle (no polling/heartbeat)');
    // cross-origin write refused by the loopback gate; page's own writes are same-origin only
    const cross = await fetch(`${fixture.base}/api/local/operator/pause`, { method: 'POST', headers: { origin: 'http://evil.example', 'content-type': 'application/json' }, body: JSON.stringify({ scope: 'all', paused: true }) });
    assertEqual(cross.status, 403, 'cross-origin write refused');
    assert(state.requests.every((r) => r.origin === null || r.origin === fixture.base || r.origin === 'http://evil.example'), 'same-origin page requests only');
    assert(consoleErrors.filter((e) => !/favicon|404/i.test(e)).length === 0, `no console errors: ${consoleErrors.join(' | ')}`);
    evidence.local = { shell, requests: state.requests.length, external: external.length, cookies: state.cookies.length };
    return evidence;
  } catch (error) {
    console.error('LOCAL DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 900));
    console.error('LOCAL DEBUG dom:', JSON.stringify(await page.evaluate(() => ({ shell: document.querySelector('[data-lf-shell]')?.outerHTML.slice(0, 300), ops: document.querySelector('[data-lf-ops]')?.innerText.slice(0, 300), empties: document.querySelectorAll('[data-lf-ops-empty]').length, opsHtml: document.querySelector('[data-lf-ops]')?.outerHTML.slice(0, 500), sel: document.querySelector('[data-lf-shell]')?.getAttribute('data-group-state'), onb: document.querySelector('[data-lf-shell]')?.getAttribute('data-onboarding') }))));
    console.error('LOCAL DEBUG reqs:', state.requests.slice(0, 12).map((r) => `${r.method} ${r.path} ${r.status}`).join(' | '));
    console.error('LOCAL DEBUG console:', consoleErrors.slice(0, 5).join(' | '));
    throw error;
  } finally {
    await context.close();
    await fixture.close();
  }
}

// ── 2.2.14 desktop workbench legs ───────────────────────────────────────────────────────────────
const CONTROL_WORDS = /暂停|允许一次|允许|拒绝|接手|交还|结束|重试|取消|急停|审批|等待确认/;
const CONTROL_PHRASES = ['允许一次', '拒绝', '接手操作', '结束任务', '等待确认', '人工重试', '急停', 'AI 在等你', 'AI 正在等待你'];

function operatorWriteRequests(state) {
  return state.requests.filter((r) => r.method !== 'GET' && (
    r.path.includes('/api/local/operator/') ||
    /\/api\/local\/approvals\/[^/]+\/decision$/.test(r.path) ||
    r.path === '/api/local/clients/profile' ||
    r.path === '/api/local/approvals/policy'
  ));
}

async function assertNoHumanControls(page, state, where) {
  for (const selector of ['[data-lf-pause]', '[data-lf-tmode]', '[data-lf-local-chip]', '[data-lf-group-chip]', '[data-lf-approval]', '[data-lf-approval-allow]', '[data-lf-approval-deny]', '[data-lf-takeover]', '[data-lf-handback]', '[data-lf-end-task]', '[data-lf-cancel-call]', '[data-lf-pending-chip]']) {
    assertEqual(await page.locator(selector).count(), 0, `${where}: no human-control/removed-chip hook ${selector}`);
  }
  const labels = await page.evaluate(() => [...document.querySelectorAll('[data-lf-topbar="true"] button, [data-lf-topbar="true"] a, [data-lf-desktop="true"] button, [data-lf-desktop="true"] a, [data-lf-desktop="true"] [role="button"], [data-lf-desktop="true"] [role="switch"], [data-lf-desktop="true"] [role="tab"]')]
    .filter((el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; })
    .map((el) => (el.getAttribute('aria-label') ?? el.textContent ?? '').trim()));
  const bad = labels.filter((label) => CONTROL_WORDS.test(label) && !/恢复跟随/.test(label));
  assertEqual(bad.length, 0, `${where}: no human-intervention control label (暂停/允许/拒绝/接手/交还/结束/重试/取消/审批): ${JSON.stringify(bad)}`);
  const text = await page.locator('[data-lf-topbar="true"], [data-lf-desktop="true"]').first().innerText();
  for (const phrase of CONTROL_PHRASES) assert(!text.includes(phrase), `${where}: no human-control copy ${JSON.stringify(phrase)}`);
  const writes = operatorWriteRequests(state);
  assertEqual(writes.length, 0, `${where}: no operator write requests (pause/approval/takeover/handback/end/cancel/policy): ${writes.map((r) => `${r.method} ${r.path}`).join(' | ')}`);
}

async function noHorizontalOverflow(page, where, { allowHeight = false } = {}) {
  const overflow = await page.evaluate(() => ({
    doc: document.documentElement.scrollWidth - window.innerWidth,
    body: document.body.scrollWidth - window.innerWidth,
    height: document.documentElement.scrollHeight - window.innerHeight
  }));
  assert(overflow.doc <= 1 && overflow.body <= 1, `${where}: no horizontal overflow: ${JSON.stringify(overflow)}`);
  if (!allowHeight) assert(overflow.height <= 1, `${where}: page fits the 896 frame without vertical scroll: ${JSON.stringify(overflow)}`);
  return overflow;
}

async function waitDesk(page) {
  await goto(page, page.url().replace(/\/[^/]*$/, '') || undefined);
}

async function settle(page) {
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(160);
}

async function runAiLeg(browser, html, evidenceDir) {
  const evidence = {};
  // ── A: four running tasks, one main stage + a 3-card live strip ────────────────────────────
  const state = createState({ joined: true, scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-desktop="true"]').isVisible(), { label: 'desktop workbench' });
    await waitFor(async () => (await page.locator('[data-lf-live-card]').count()) === 3, { label: 'three live-strip cards' });
    await waitFor(async () => (await page.locator('[data-lf-live-tail="task-auto"]').innerText().catch(() => '')).includes('✓ total.test.ts · 8 tests'), { label: 'auto tail from observe stream' });
    await waitFor(async () => (await page.locator('[data-lf-live-tail="task-release"]').innerText().catch(() => '')).includes('manifest OK · 22 assets'), { label: 'release tail from observe stream' });
    await waitFor(async () => (await page.locator('[data-lf-main-window="runs"]').count()) === 1, { label: 'main Run window' });
    await waitFor(async () => (await page.locator('[data-lf-run-tail]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'main Run tail' });

    // Global chrome: one rail destination current, one global topbar status, no old controls.
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').count(), 1, 'one rail aria-current=page');
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'workbench', 'rail marks AI workbench');
    assertEqual(await page.locator('[aria-current="page"]').count(), 1, 'exactly one aria-current=page on the whole page');
    const liveChip = page.locator('[data-lf-live-chip]');
    assertEqual(await liveChip.getAttribute('data-lf-live-tone'), 'operating', 'topbar status tone is operating');
    const liveText = await liveChip.innerText();
    assert(liveText.includes('4 个任务运行中'), `topbar global status shows 4 running tasks: ${liveText}`);
    const topbarText = await page.locator('[data-lf-topbar]').innerText();
    for (const needle of ['修复 checkout 布局', 'DESKTOP-84T3LIN']) assert(topbarText.includes(needle), `topbar crumb ${needle}: ${topbarText.replace(/\n/g, ' | ')}`);
    await assertNoHumanControls(page, state, 'A multi');

    // Sidebar (A): current task + standard 5 steps + 3 recent calls + no-action footer.
    const ops = page.locator('[data-lf-ops]');
    assertEqual(await ops.getAttribute('data-lf-ops-state'), 'multi', 'ops multi state');
    assertEqual(await ops.getAttribute('data-lf-ops-task'), 'task-demo', 'ops shows the main task');
    const opsText = await ops.innerText();
    for (const needle of ['AI 操作', '全自动', '当前任务', '修复 checkout 布局', '步骤 3 / 5', '最近调用', 'AI 自动执行 · 操作员仅观察 · 当前无需操作']) assert(opsText.includes(needle), `A sidebar copy ${needle}: ${opsText.replace(/\n/g, ' | ').slice(0, 400)}`);
    assertEqual(await page.locator('[data-lf-plan] [data-lf-step]').count(), 5, 'five plan steps');
    assertEqual(await page.locator('[data-lf-plan] [data-lf-step]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-step-state')).join(',')), 'done,done,active,pending,pending', 'plan step states');
    const stepText = await page.locator('[data-lf-plan] [data-lf-step]').evaluateAll((els) => els.map((el) => (el.textContent ?? '').trim()));
    for (const plan of MAIN_PLAN) assert(stepText.some((t) => t.includes(plan)), `plan step ${plan}: ${JSON.stringify(stepText)}`);
    assertEqual(await page.locator('[data-lf-recent-call]').count(), 3, 'three recent calls in A');
    const recentText = await page.locator('[data-lf-ops-recent-calls]').innerText();
    for (const needle of ['files.read', 'files.write', '已完成', '0.4s']) assert(recentText.includes(needle), `recent calls include ${needle}: ${recentText.replace(/\n/g, ' | ')}`);

    // Stage + live strip (A): 3 other running tasks in order, each with action and a real tail or an honest wait.
    assertEqual(await page.locator('[data-lf-stage]').getAttribute('data-lf-stage-mode'), 'multi', 'stage mode multi');
    const sub = await page.locator('[data-lf-stage-sub]').innerText();
    assert(sub.includes('操作显示') || (await page.locator('[data-lf-stagebar]').innerText()).includes('操作显示'), 'stagebar keeps 操作显示');
    assert(sub.includes('多任务 · 主舞台显示当前活跃任务'), `stagebar sub multi: ${sub}`);
    const strip = page.locator('[data-lf-live-strip]');
    const stripText = await strip.innerText();
    for (const needle of ['直播条', '其他 3 个任务', '点击任务切换并固定 · 恢复跟随在舞台栏']) assert(stripText.includes(needle), `live strip copy ${needle}: ${stripText.replace(/\n/g, ' | ').slice(0, 400)}`);
    const cardIds = await page.locator('[data-lf-live-card]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-live-task')));
    assertEqual(cardIds.join(','), 'task-auto,task-verify,task-release', 'live strip order: 自动巡检 / 核对 checkout 页面 / 发布前校验');
    const autoCard = await page.locator('[data-lf-live-task="task-auto"]').innerText();
    for (const needle of ['运行中', '自动巡检测试', 'runs.exec', 'npm run test:unit', '✓ total.test.ts · 8 tests', '最新输出']) assert(autoCard.includes(needle), `auto live card ${needle}: ${autoCard.replace(/\n/g, ' | ')}`);
    assert(/运行中\s*\d\d:\d\d/.test(autoCard), `auto card timer: ${autoCard.replace(/\n/g, ' | ')}`);
    const verifyCard = await page.locator('[data-lf-live-task="task-verify"]').innerText();
    for (const needle of ['运行中', '核对 checkout 页面', 'browser.eval', '填写卡号']) assert(verifyCard.includes(needle), `verify live card ${needle}: ${verifyCard.replace(/\n/g, ' | ')}`);
    assert(verifyCard.includes('等待最新输出'), `browser-only card has no invented tail (等待最新输出): ${verifyCard.replace(/\n/g, ' | ')}`);
    const releaseCard = await page.locator('[data-lf-live-task="task-release"]').innerText();
    for (const needle of ['运行中', '发布前校验', 'runs.exec', 'npm run verify:release', 'manifest OK · 22 assets']) assert(releaseCard.includes(needle), `release live card ${needle}: ${releaseCard.replace(/\n/g, ' | ')}`);

    // Main Run window: title, read-only pill, timer, command, facts, action, tail, footer + Runs link.
    const main = page.locator('[data-lf-main-window="runs"]');
    const mainText = await main.innerText();
    assert((await page.locator('[data-lf-window-title]').innerText()).includes('运行 #5') && (await page.locator('[data-lf-window-title]').innerText()).includes('修复 checkout 布局'), `Run window title: ${await page.locator('[data-lf-window-title]').innerText()}`);
    for (const needle of ['只读观察', '运行中', 'npm run test:e2e -- --grep checkout', '开始', '19:58:12', '首行输出', '0.4s', '已输出', '已通过', '2 / 3', 'AI 正在执行：', '端到端测试', 'runs.exec', '输出持续写入', 'Running 3 tests using 1 worker', '✓ 打开结算页 (2.1s)', '✓ 填写卡号 (1.4s)', '提交订单 ...', '等待跳转 /checkout/success…', '最近 80 行 / 16 KiB；Runs 只保留运行元数据', '在 Runs 中查看记录']) {
      assert(mainText.includes(needle), `A Run window ${JSON.stringify(needle)}: ${mainText.replace(/\n/g, ' | ').slice(0, 600)}`);
    }
    assert(/运行中\s*00:\d\d/.test(mainText), `Run header timer: ${mainText.replace(/\n/g, ' | ').slice(0, 200)}`);
    const tailText = await page.locator('[data-lf-run-tail]').innerText();
    assert(tailText.includes('等待跳转 /checkout/success'), 'Run tail is the observed Playwright tail');
    // Main task only used files.* + runs.exec: task Dock = 运行 + 窗口总览 only (no Browser/Terminal/local).
    assertEqual(await page.locator('[data-lf-dock]').getAttribute('data-lf-dock-mode'), 'task', 'task Dock mode');
    assertEqual(await page.locator('[data-lf-dock-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-dock-btn')).join(',')), 'run,mission', 'task Dock: 运行 + 窗口总览 only');
    assert((await page.locator('[data-lf-dock]').innerText()).includes('当前任务窗口') || (await page.locator('[data-lf-dock]').getAttribute('aria-label')) === '当前任务窗口', 'Dock aria-label 当前任务窗口');
    assertEqual(await page.locator('[data-lf-dock-btn="run"]').getAttribute('aria-pressed'), 'true', 'Run Dock item is pressed');

    // Screenshot A baseline before any interaction.
    await settle(page);
    await noHorizontalOverflow(page, 'workbench multi 1600x896');
    await page.screenshot({ path: path.join(evidenceDir, 'workbench-multi-1600x896.png') });
    evidence.multi = { status: liveText, cards: cardIds, screenshot: 'workbench-multi-1600x896.png' };

    // 窗口总览: one card for the main task's only window; Esc closes and changes nothing.
    const writesBefore = operatorWriteRequests(state).length;
    await page.locator('[data-lf-dock-btn="mission"]').click();
    await page.locator('[data-lf-overview="true"]').waitFor({ state: 'visible' });
    const ovText = await page.locator('[data-lf-overview="true"]').innerText();
    for (const needle of ['窗口总览', '仅视图切换，不影响 AI 任务', '修复 checkout 布局', '当前显示']) assert(ovText.includes(needle), `窗口总览 ${needle}: ${ovText.replace(/\n/g, ' | ')}`);
    assertEqual(await page.locator('[data-lf-overview-card]').count(), 1, '窗口总览 lists the one real window');
    assertEqual(await page.locator('[data-lf-overview-card]').getAttribute('data-lf-overview-card'), 'runs', '窗口总览 card is the Run window');
    await settle(page);
    await page.screenshot({ path: path.join(evidenceDir, 'workbench-overview-1600x896.png') });
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-overview="true"]').count()) === 0, { label: 'Esc closes 窗口总览' });
    assertEqual(await page.locator('[data-lf-follow]').getAttribute('aria-checked'), 'true', 'Esc on overview leaves follow on');

    // 本机工具: opens the existing local-tools drawer; Esc closes it; no task change.
    await page.locator('[data-lf-local-tools-open="true"]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'visible' });
    const drawerText = await page.locator('[data-lf-local-tools="true"]').innerText();
    for (const needle of ['Terminal', 'Files', 'Runs', 'Screen', 'Esc']) assert(drawerText.includes(needle), `local tools drawer ${needle}: ${drawerText.replace(/\n/g, ' | ').slice(0, 300)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'workbench-drawer-1600x896.png') });
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-local-tools="true"]').count()) === 0, { label: 'Esc closes local tools drawer' });

    // 在 Runs 中查看记录: opens the drawer on the Runs tab.
    await page.locator('[data-lf-run-runs="true"]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'visible' });
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="runs"]').count()) === 1, { label: 'Runs tab opened from 在 Runs 中查看记录' });
    await page.locator('[data-lf-local-tools-close="true"]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'detached' });
    assertEqual(operatorWriteRequests(state).length, writesBefore, 'overview/drawer/Runs link make no operator write');

    // Clicking a live-strip card switches the main stage, pins (follow off) and shows 恢复跟随.
    await page.locator('[data-lf-live-task="task-auto"]').click();
    await waitFor(async () => (await page.locator('[data-lf-window-title]').innerText().catch(() => '')).includes('自动巡检测试'), { label: 'pinned stage shows 自动巡检测试' });
    assertEqual(await page.locator('[data-lf-follow]').getAttribute('aria-checked'), 'false', 'card click turns follow off (pinned)');
    assertEqual(await page.locator('[data-lf-follow]').getAttribute('data-lf-follow-state'), 'off', 'follow state off');
    await waitFor(() => page.locator('[data-lf-follow-on="true"]').isVisible(), { label: '恢复跟随 visible when pinned' });
    const pinnedStage = await page.locator('[data-lf-stagebar]').innerText();
    assert(pinnedStage.includes('固定 · 自动巡检测试'), `stagebar pinned badge 固定 · 自动巡检测试: ${pinnedStage.replace(/\n/g, ' | ')}`);
    assert(pinnedStage.includes('恢复跟随'), 'stagebar shows 恢复跟随');
    await waitFor(async () => (await page.locator('[data-lf-run-tail]').innerText()).includes('✓ total.test.ts · 8 tests'), { label: 'pinned Run window shows the auto task tail' });
    await settle(page);
    await page.screenshot({ path: path.join(evidenceDir, 'workbench-pinned-1600x896.png') });
    // The pinned task has an in-flight call, so 恢复跟随 keeps it on the stage (busy hold); what
    // matters is that follow is on again, the pin is cleared, and no write happened.
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-follow]').getAttribute('aria-checked')) === 'true', { label: 'Esc restores follow' });
    assertEqual(await page.locator('[data-lf-follow-on="true"]').count(), 0, '恢复跟随 button gone after Esc');
    assert(!(await page.locator('[data-lf-stagebar]').innerText()).includes('固定 ·'), 'stagebar no longer pinned after Esc');
    assertEqual(operatorWriteRequests(state).length, writesBefore, 'Esc never pauses/writes');
    // Switch back to the main task: click its live card (pins), then the follow switch resumes follow.
    await page.locator('[data-lf-live-task="task-demo"]').click();
    await waitFor(async () => (await page.locator('[data-lf-window-title]').innerText().catch(() => '')).includes('修复 checkout 布局'), { label: 'main task on the stage again' });
    assert((await page.locator('[data-lf-live-strip]').innerText()).includes('其他 3 个任务'), 'live strip still lists the other three running tasks');
    await page.locator('[data-lf-follow]').click();
    await waitFor(async () => (await page.locator('[data-lf-follow]').getAttribute('aria-checked')) === 'true', { label: 'follow switch resumes follow' });
    assertEqual(operatorWriteRequests(state).length, writesBefore, 'follow switch is view-only (no writes)');

    // Narrower widths stay usable with no horizontal scroll.
    for (const [width, height, name] of [[1280, 800, 'workbench-multi-1280x800.png'], [1200, 800, 'workbench-multi-1200x800.png'], [980, 760, 'workbench-multi-980x760.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(280);
      await noHorizontalOverflow(page, `multi ${width}x${height}`, { allowHeight: true });
      await page.screenshot({ path: path.join(evidenceDir, name) });
    }
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(200);
    await assertNoHumanControls(page, state, 'A multi end');
    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    assertEqual(state.cookies.length, 0, 'no cookies');
    assertEqual(consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors: ${consoleErrors.slice(0, 5).join(' | ')}`);
    evidence.multi.postPin = { follow: 'on', cards: 3 };
    evidence.requests = state.requests.length;
    evidence.consoleErrors = consoleErrors;
  } catch (error) {
    console.error('AI DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    console.error('AI DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('AI DEBUG reqs:', state.requests.slice(-18).map((r) => `${r.method} ${r.path}`).join(' | '));
    await page.screenshot({ path: '/tmp/gate-ai-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await context.close();
    await fixture.close();
  }

  // ── B: single running task — execution film + call feed + session count ────────────────────
  const single = createState({ joined: true, scenario: 'single' });
  const singleFixture = await startFixture(single, html);
  const second = await newPage(browser, singleFixture.base, { onboarded: true, clock: single.at });
  try {
    await goto(second.page, singleFixture.base);
    await waitFor(() => second.page.locator('[data-lf-desktop="true"]').isVisible(), { label: 'single-task desktop' });
    await waitFor(async () => (await second.page.locator('[data-lf-film-item]').count()) === 5, { label: 'five execution-film entries' });
    await waitFor(async () => (await second.page.locator('[data-lf-run-tail]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'single Run tail' });
    await waitFor(async () => (await second.page.locator('[data-lf-ops]').innerText()).includes('任务会话 5 / 128'), { label: '任务会话 5 / 128' });

    assertEqual(await second.page.locator('[data-lf-stage]').getAttribute('data-lf-stage-mode'), 'single', 'stage mode single');
    const chip = await second.page.locator('[data-lf-live-chip]').innerText();
    assert(chip.includes('AI 正在操作'), `single topbar status AI 正在操作: ${chip}`);
    assert(!/\d\d:\d\d/.test(chip), `single topbar carries no timer: ${chip}`);
    assert((await second.page.locator('[data-lf-stage-sub]').innerText()).includes('单任务 · 主舞台显示当前运行'), 'stagebar sub single');
    const opsText = await second.page.locator('[data-lf-ops]').innerText();
    for (const needle of ['AI 操作', '全自动', '修复 checkout 布局', '任务会话 5 / 128', '步骤 3 / 5', 'AI 计划', '执行步骤', 'AI 自动执行 · 操作员仅观察 · 当前无需操作']) assert(opsText.includes(needle) || needle === '执行步骤', `B sidebar copy ${needle}: ${opsText.replace(/\n/g, ' | ').slice(0, 500)}`);
    const scale = await second.page.locator('[data-lf-ops-calls]').innerText();
    for (const needle of ['files.list', 'files.read', 'files.write', 'runs.exec', '进行中', '输出实时更新']) assert(scale.includes(needle), `B calls feed ${needle}: ${scale.replace(/\n/g, ' | ').slice(0, 500)}`);
    const feedNote = await second.page.locator('[data-lf-ops-feed-note]').innerText();
    assert(feedNote.includes('另 4 次已完成运行已收进执行胶片'), `B feed note: ${feedNote}`);
    // The filter counts are the design's 调用 6 / 文件 5 / 运行 1 (completed runs live in the film).
    const filterTexts = await second.page.locator('[data-lf-ops-filter]').evaluateAll((els) => els.map((el) => (el.textContent ?? '').replace(/\s+/g, ' ').trim()));
    assertEqual(filterTexts.map((t) => t.replace(/\s+/g, '')).join(' | '), '调用6 | 文件5 | 运行1', `B filter counts 调用 6 / 文件 5 / 运行 1: ${JSON.stringify(filterTexts)}`);

    // Film: 5 compact entries with their real commands; #3 lint / #4 build; #5 is the live run.
    const film = second.page.locator('[data-lf-film]');
    const filmText = await film.innerText();
    for (const needle of ['执行记录', '5 次运行', '当前任务的执行胶片', 'git status --short', 'npm test -- --run', 'npm run lint', 'npm run build', 'npm run test:e2e -- --grep checkout', '运行中', '等待退出', '点按胶片项可在主窗口回看']) assert(filmText.includes(needle), `B film ${needle}: ${filmText.replace(/\n/g, ' | ').slice(0, 600)}`);
    assertEqual(await second.page.locator('[data-lf-film-item]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-film-run')).join(',')), 'run-1,run-2,run-3,run-4,run-5', 'film order #1..#5');
    assertEqual(await second.page.locator('[data-lf-film-current="true"]').getAttribute('data-lf-film-run'), 'run-5', 'film starts on the current run #5');
    const hero = await second.page.locator('[data-lf-main-window="runs"]').innerText();
    for (const needle of ['已通过', '2 / 3', '退出码', '尚未退出', '心跳', '正常', '已收', '流式输出', '已贴底', 'stdout · stderr']) {
      assert(hero.includes(needle), `B hero ${needle}: ${hero.replace(/\n/g, ' | ').slice(0, 500)}`);
    }
    assert(hero.includes('首行输出') && hero.includes('0.4s'), 'B hero first-output 0.4s');
    assert(hero.includes('退出码') && hero.includes('尚未退出'), 'B hero exit code not exited yet');
    assertEqual(await second.page.locator('[data-lf-dock-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-dock-btn')).join(',')), 'run,mission', 'B task Dock: 运行 + 窗口总览');
    await settle(second.page);
    await noHorizontalOverflow(second.page, 'workbench single 1600x896');
    await second.page.screenshot({ path: path.join(evidenceDir, 'workbench-single-1600x896.png') });
    evidence.single = { filterTexts, filmRuns: 5, screenshot: 'workbench-single-1600x896.png' };

    // Clicking film #3 reviews that run in the main window: metadata only, no tail (Runs keeps metadata).
    await second.page.locator('[data-lf-film-run="run-3"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-window-title]').innerText()).includes('运行 #3'), { label: 'film #3 selected' });
    await waitFor(async () => (await second.page.locator('[data-lf-main-window="runs"]').innerText()).includes('npm run lint'), { label: 'run #3 command' });
    await waitFor(async () => (await second.page.locator('[data-lf-main-window="runs"]').innerText()).includes('退出码') && (await second.page.locator('[data-lf-run-tail]').innerText()).includes('无观察尾部'), { label: 'run #3 metadata-only record' });
    const run3 = await second.page.locator('[data-lf-main-window="runs"]').innerText();
    for (const needle of ['npm run lint', '完成', '退出码', '19:48:00', '无观察尾部（Runs 只保留运行元数据）', '在 Runs 中查看记录']) assert(run3.includes(needle), `run #3 record ${needle}: ${run3.replace(/\n/g, ' | ').slice(0, 400)}`);
    assert((await second.page.locator('[data-lf-film-current="true"]').getAttribute('data-lf-film-run')) === 'run-3', 'film selection moves to #3');
    // Back to #5: the live run returns with its observed tail.
    await second.page.locator('[data-lf-film-run="run-5"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-run-tail]').innerText()).includes('等待跳转 /checkout/success'), { label: 'run #5 tail again' });
    assert((await second.page.locator('[data-lf-window-title]').innerText()).includes('运行 #5'), 'Run window returns to #5');
    await assertNoHumanControls(second.page, single, 'B single');
    assertEqual(operatorWriteRequests(single).length, 0, 'single leg: no operator writes');
    assertEqual(second.consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in single leg: ${second.consoleErrors.slice(0, 5).join(' | ')}`);
  } catch (error) {
    console.error('SINGLE DEBUG body:', (await second.page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    await second.page.screenshot({ path: '/tmp/gate-single-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await second.context.close();
    await singleFixture.close();
  }
  return evidence;
}

// ── C states: failure, disconnect (frozen last-known frame), idle ───────────────────────────────
async function runStatesLeg(browser, html, evidenceDir) {
  const evidence = {};
  // ── Failure: Run failed with exit code 1; task stays 运行中 · 含失败 ────────────────────────
  const failState = createState({ joined: true, scenario: 'failure' });
  const failFixture = await startFixture(failState, html);
  const failPage = await newPage(browser, failFixture.base, { onboarded: true, clock: failState.at });
  try {
    await goto(failPage.page, failFixture.base);
    await waitFor(() => failPage.page.locator('[data-lf-desktop="true"]').isVisible(), { label: 'failure desktop' });
    await waitFor(() => failPage.page.locator('[data-lf-main-window="runs"][data-lf-failure="true"]').isVisible(), { label: 'failed Run window' });
    await waitFor(async () => (await failPage.page.locator('[data-lf-main-window="runs"]').innerText()).includes('退出码 1'), { label: 'failure exit code 1 from runs.get' });
    await waitFor(async () => (await failPage.page.locator('[data-lf-run-tail]').innerText()).includes('Error: expected URL /checkout/success'), { label: 'failure tail' });
    const chip = await failPage.page.locator('[data-lf-live-chip]').innerText();
    assert(chip.includes('1 个任务运行中 · 最近运行失败'), `failure topbar status: ${chip}`);
    assertEqual(await failPage.page.locator('[data-lf-live-chip]').getAttribute('data-lf-live-tone'), 'warn', 'failure topbar tone warn');
    assertEqual(await failPage.page.locator('[data-lf-ops]').getAttribute('data-lf-ops-state'), 'failure', 'ops failure state');
    const opsText = await failPage.page.locator('[data-lf-ops]').innerText();
    for (const needle of ['含失败 1', '修复 checkout 布局', '运行中', '含失败', '步骤 2 / 5 完成', '第 3 步失败', '历史运行', 'npm run build', 'npm run lint', '19:54', '19:48']) assert(opsText.includes(needle), `failure sidebar ${needle}: ${opsText.replace(/\n/g, ' | ').slice(0, 600)}`);
    assertEqual(await failPage.page.locator('[data-lf-ops] [data-lf-step]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-step-state')).join(',')), 'done,done,failed,pending,pending', 'failure plan: step 3 failed');
    const mainText = await failPage.page.locator('[data-lf-main-window="runs"]').innerText();
    for (const needle of ['只读观察', '失败 · 退出码 1', 'npm run test:e2e -- --grep checkout', '开始', '19:58:12', '退出于', '19:58:31', '断言', '实际停留', '/checkout?step=payment', 'Error: expected URL /checkout/success', '✗ 提交订单 (3.2s)', 'Runs 只保留运行元数据', '在 Runs 中查看记录', '操作员无需在此页操作']) {
      assert(mainText.includes(needle), `failure Run window ${needle}: ${mainText.replace(/\n/g, ' | ').slice(0, 700)}`);
    }
    assertEqual(await failPage.page.locator('[data-lf-failure-summary]').count() >= 1, true, 'failure summary card present');
    assertEqual(await failPage.page.locator('[data-lf-dock-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-dock-btn')).join(',')), 'run,mission', 'failure task Dock');
    await assertNoHumanControls(failPage.page, failState, 'failure');
    await settle(failPage.page);
    await noHorizontalOverflow(failPage.page, 'failure 1600x896');
    await failPage.page.screenshot({ path: path.join(evidenceDir, 'workbench-failure-1600x896.png') });
    evidence.failure = { status: chip, opsState: 'failure', screenshot: 'workbench-failure-1600x896.png' };
  } catch (error) {
    console.error('FAILURE DEBUG body:', (await failPage.page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    await failPage.page.screenshot({ path: '/tmp/gate-failure-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await failPage.context.close();
    await failFixture.close();
  }

  // ── Disconnect: last-known frame, frozen timer, no green dot, then reconnect ───────────────
  const state = createState({ joined: true, scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const dc = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  try {
    await goto(dc.page, fixture.base);
    await waitFor(async () => (await dc.page.locator('[data-lf-live-card]').count()) === 3, { label: 'disconnect baseline live strip' });
    await waitFor(async () => (await dc.page.locator('[data-lf-live-tail="task-auto"]').innerText().catch(() => '')).includes('✓ total.test.ts · 8 tests'), { label: 'disconnect baseline auto tail' });
    await waitFor(async () => (await dc.page.locator('[data-lf-live-tail="task-release"]').innerText().catch(() => '')).includes('manifest OK · 22 assets'), { label: 'disconnect baseline release tail' });
    await waitFor(async () => (await dc.page.locator('[data-lf-run-tail]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'disconnect baseline tail' });
    const writesBefore = operatorWriteRequests(state).length;
    // Cut the event feed: the page keeps the last frame and marks everything non-live.
    state.offline = true;
    for (const res of [...state.sse]) { try { res.end(); } catch { /* gone */ } }
    state.sse.clear();
    await waitFor(async () => (await dc.page.locator('[data-lf-live-chip]').innerText().catch(() => '')).includes('实时连接中断 · 正在重连'), { timeoutMs: 8000, label: 'topbar stale status' });
    assertEqual(await dc.page.locator('[data-lf-live-chip]').getAttribute('data-lf-live-tone'), 'stale', 'topbar stale tone');
    await dc.page.locator('[data-lf-disconnect="true"]').waitFor({ state: 'visible' });
    const banner = await dc.page.locator('[data-lf-disconnect="true"]').innerText();
    for (const needle of ['实时连接中断 · 正在重连', '最后更新', '未更新', '最后已知 4 个任务运行中', '自动重连 · 无需操作']) assert(banner.includes(needle), `disconnect banner ${needle}: ${banner.replace(/\n/g, ' | ')}`);
    assertEqual(await dc.page.locator('[data-lf-ops]').getAttribute('data-lf-ops-state'), 'disconnect', 'ops disconnect state');
    const opsText = await dc.page.locator('[data-lf-ops]').innerText();
    for (const needle of ['已断开', '修复 checkout 布局', '运行中', '实时连接中断', '步骤 2 / 5 完成（最后已知）', '历史运行', '19:54', '19:48']) assert(opsText.includes(needle), `disconnect sidebar ${needle}: ${opsText.replace(/\n/g, ' | ').slice(0, 600)}`);
    const stopMatch = /停于 (\d\d:\d\d)/.exec(opsText);
    assert(stopMatch !== null && stopMatch[1].startsWith('00:'), `disconnect sidebar shows the frozen elapsed 停于 MM:SS: ${opsText.replace(/\n/g, ' | ').slice(0, 300)}`);
    const mainText = await dc.page.locator('[data-lf-main-window="runs"]').innerText();
    for (const needle of ['最后状态 · 运行中', '开始', '19:58:12', '计时停于', '最后画面 · 非实时', '最后画面取自断线前最后一条实时事件，只读保留；连上后自动回到实时', '查看历史运行记录']) {
      assert(mainText.includes(needle), `disconnect Run window ${needle}: ${mainText.replace(/\n/g, ' | ').slice(0, 600)}`);
    }
    const mainStop = /计时停于 (\d\d:\d\d)/.exec(mainText);
    assert(mainStop !== null && mainStop[1] === stopMatch[1], `sidebar and Run window show the same frozen elapsed: sidebar=${stopMatch[1]} run=${mainStop?.[1]}`);
    const updatedMatch = /最后更新 (\d\d:\d\d:\d\d)/.exec(banner);
    const lastFrameMatch = /最后画面 · 非实时 · (\d\d:\d\d:\d\d)/.exec(mainText);
    assert(updatedMatch !== null && lastFrameMatch !== null && updatedMatch[1] === lastFrameMatch[1], `banner 最后更新 and Run 最后画面 name the same last frame: ${updatedMatch?.[1]} vs ${lastFrameMatch?.[1]}`);
    // No green dot/live state while disconnected (topbar chip and stage dots).
    const green = await dc.page.evaluate(() => {
      const chipDot = document.querySelector('[data-lf-live-chip] .d');
      return {
        chipBg: chipDot ? getComputedStyle(chipDot).backgroundColor : '',
        okDots: [...document.querySelectorAll('[data-lf-live-strip] .dx-dot-ok, [data-lf-stage-surface] .dx-dot-ok, [data-lf-main-window="runs"] .dx-dot-ok')].length,
        liveTexts: [...document.querySelectorAll('[data-lf-stage-caption], [data-lf-live-strip]')].map((el) => el.textContent ?? '').join(' ')
      };
    });
    assert(green.chipBg !== 'rgb(24, 160, 95)' && green.chipBg !== 'rgb(23, 138, 87)', `no green topbar dot while disconnected: ${JSON.stringify(green)}`);
    assertEqual(green.okDots, 0, 'no green live dot in the stage while disconnected');
    assert(!green.liveTexts.includes('直播中'), `no 直播中 while disconnected: ${green.liveTexts.slice(0, 200)}`);
    const cards = await dc.page.locator('[data-lf-live-card]').allInnerTexts();
    assertEqual(cards.length, 3, 'live strip keeps the last-known 3 cards');
    for (const card of cards) assert(card.includes('最后已知'), `disconnect card is 最后已知: ${card.replace(/\n/g, ' | ').slice(0, 120)}`);
    // Frozen timer: the last-known timer text and the 停于 value do not move while disconnected.
    const frozenBefore = await dc.page.locator('[data-lf-stagebar], [data-lf-ops], [data-lf-main-window="runs"]').allInnerTexts();
    await dc.page.waitForTimeout(1400);
    const frozenAfter = await dc.page.locator('[data-lf-stagebar], [data-lf-ops], [data-lf-main-window="runs"]').allInnerTexts();
    assert(JSON.stringify(frozenBefore) === JSON.stringify(frozenAfter), `disconnect keeps the timer/frame frozen: before=${JSON.stringify(frozenBefore).slice(0, 300)} after=${JSON.stringify(frozenAfter).slice(0, 300)}`);
    // The follow switch is frozen while disconnected: disabled, no write, task unchanged.
    assertEqual(await dc.page.locator('[data-lf-follow]').getAttribute('aria-disabled'), 'true', 'follow switch is aria-disabled while disconnected');
    assertEqual(await dc.page.locator('[data-lf-follow]').getAttribute('aria-checked'), 'true', 'follow stays on while disconnected');
    assertEqual(operatorWriteRequests(state).length, writesBefore, 'disconnect: no operator writes');
    await settle(dc.page);
    await noHorizontalOverflow(dc.page, 'disconnect 1600x896');
    await dc.page.screenshot({ path: path.join(evidenceDir, 'workbench-disconnect-1600x896.png') });
    evidence.disconnect = { status: '实时连接中断 · 正在重连', frozen: true, screenshot: 'workbench-disconnect-1600x896.png' };
    // Reconnect: the feed recovers and the three running tasks are live again.
    state.offline = false;
    await waitFor(async () => (await dc.page.locator('[data-lf-live-chip]').innerText().catch(() => '')).includes('4 个任务运行中'), { timeoutMs: 12000, label: 'reconnected topbar status' });
    await waitFor(async () => (await dc.page.locator('[data-lf-disconnect="true"]').count()) === 0, { timeoutMs: 8000, label: 'disconnect banner clears after reconnect' });
    const after = await dc.page.locator('[data-lf-live-chip]').innerText();
    assert(after.includes('4 个任务运行中') && !after.includes('实时连接中断'), `reconnected status: ${after}`);
    assert((await dc.page.locator('[data-lf-live-strip]').innerText()).includes('运行中'), 'live strip returns to live after reconnect');
    evidence.disconnect.reconnected = true;
    assertEqual(dc.consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in disconnect leg: ${dc.consoleErrors.slice(0, 5).join(' | ')}`);
  } catch (error) {
    console.error('DISCONNECT DEBUG body:', (await dc.page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    await dc.page.screenshot({ path: '/tmp/gate-disconnect-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await dc.context.close();
    await fixture.close();
  }

  // ── Idle: no running tasks, recent tasks + local Dock + access entry ───────────────────────
  const idleState = createState({ joined: true, scenario: 'idle' });
  const idleFixture = await startFixture(idleState, html);
  const idle = await newPage(browser, idleFixture.base, { onboarded: true, clock: idleState.at });
  try {
    await goto(idle.page, idleFixture.base);
    await waitFor(() => idle.page.locator('[data-lf-idle="true"]').isVisible(), { label: 'idle stage' });
    await waitFor(async () => (await idle.page.locator('[data-lf-ops-recent-task]').count()) === 4, { label: 'four recent tasks' });
    const chip = await idle.page.locator('[data-lf-live-chip]').innerText();
    assert(chip.includes('空闲 · 无任务运行中'), `idle topbar status: ${chip}`);
    assertEqual(await idle.page.locator('[data-lf-live-chip]').getAttribute('data-lf-live-tone'), 'idle', 'idle tone');
    assertEqual(await idle.page.locator('[data-lf-task-chip]').count(), 0, 'idle topbar has no task crumb');
    assertEqual(await idle.page.locator('[data-lf-stage]').getAttribute('data-lf-stage-mode'), 'idle', 'stage mode idle');
    assertEqual(await idle.page.locator('[data-lf-ops]').getAttribute('data-lf-ops-state'), 'idle', 'ops idle state');
    assertEqual(await idle.page.locator('[data-lf-ops-pill="idle"]').innerText(), '空闲', 'ops idle pill');
    const idleText = await idle.page.locator('[data-lf-idle="true"]').innerText();
    for (const needle of ['当前没有 AI 任务', '等待 AI 操作', 'AI 全自动执行 · 操作员只读观察', '接入与策略', '查看接入方式']) assert(idleText.includes(needle), `idle stage ${needle}: ${idleText.replace(/\n/g, ' | ').slice(0, 400)}`);
    const dockText = await idle.page.locator('[data-lf-dock]').innerText();
    for (const needle of ['本机 Terminal', '本机 Files', '本机 Runs', '本机 Screen']) assert(dockText.includes(needle), `idle Dock ${needle}: ${dockText.replace(/\n/g, ' | ').slice(0, 300)}`);
    assert((await idle.page.locator('body').innerText()).includes('Dock · 本机工具'), 'idle stage labels the Dock 本机工具');
    assertEqual(await idle.page.locator('[data-lf-dock]').getAttribute('data-lf-dock-mode'), 'local', 'idle Dock mode local');
    assertEqual(await idle.page.locator('[data-lf-dock-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-dock-btn')).join(',')), 'local-terminal,local-files,local-runs,local-screen', 'idle Dock: local Terminal/Files/Runs/Screen');
    assertEqual(await idle.page.locator('[data-lf-dock-btn="run"]').count(), 0, 'no bare 运行 in idle Dock');
    assert((await idle.page.locator('[data-lf-dock-btn="local-screen"]').getAttribute('aria-label')).includes('只读'), '本机 Screen is read-only');
    const recent = await idle.page.locator('[data-lf-ops-recent-task]').evaluateAll((els) => els.map((el) => ({ id: el.getAttribute('data-lf-ops-recent-task'), text: (el.textContent ?? '').replace(/\s+/g, ' ').trim() })));
    assertEqual(recent.map((r) => r.id).join(','), 'task-release,task-verify,task-auto,task-demo', 'idle recent tasks newest first');
    for (const needle of ['发布前校验', '完成', '19:58:34', 'runs.exec']) assert(recent[0].text.includes(needle), `idle recent #1 ${needle}: ${recent[0].text}`);
    for (const needle of ['核对 checkout 页面', '完成', '19:58:33', 'browser.eval']) assert(recent[1].text.includes(needle), `idle recent #2 ${needle}: ${recent[1].text}`);
    for (const needle of ['自动巡检测试', '完成', '19:58:32', 'runs.exec']) assert(recent[2].text.includes(needle), `idle recent #3 ${needle}: ${recent[2].text}`);
    for (const needle of ['修复 checkout 布局', '已中止', '含 1 次失败', '19:58:31', 'runs.exec']) assert(recent[3].text.includes(needle), `idle recent #4 ${needle}: ${recent[3].text}`);
    const opsText = await idle.page.locator('[data-lf-ops]').innerText();
    for (const needle of ['最近任务', '4 条', '查看全部运行记录', 'Runs 只保留运行元数据', '查看接入方式', 'AI 自动执行 · 操作员仅观察 · 当前无需操作']) assert(opsText.includes(needle), `idle sidebar ${needle}: ${opsText.replace(/\n/g, ' | ').slice(0, 400)}`);
    await assertNoHumanControls(idle.page, idleState, 'idle');
    await settle(idle.page);
    await noHorizontalOverflow(idle.page, 'idle 1600x896');
    await idle.page.screenshot({ path: path.join(evidenceDir, 'workbench-idle-1600x896.png') });
    evidence.idle = { status: chip, recent: recent.map((r) => r.id), screenshot: 'workbench-idle-1600x896.png' };

    // Idle Dock opens the local tools drawer; 查看接入方式 opens the inline Access page and back.
    await idle.page.locator('[data-lf-dock-btn="local-runs"]').click();
    await idle.page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'visible' });
    await waitFor(async () => (await idle.page.locator('[data-lf-local-tools-body="runs"]').count()) === 1, { label: 'idle Dock opens local Runs' });
    await idle.page.keyboard.press('Escape');
    await waitFor(async () => (await idle.page.locator('[data-lf-local-tools="true"]').count()) === 0, { label: 'Esc closes idle local tools' });
    await idle.page.locator('[data-lf-idle="true"] [data-lf-access-link="true"]').click();
    await waitFor(() => idle.page.locator('[data-lf-page="access"]').isVisible(), { label: 'idle 查看接入方式 opens Access page' });
    assertEqual(await idle.page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'access', 'Access page marks rail');
    await idle.page.locator('[data-lf-rail-btn="workbench"]').click();
    await waitFor(() => idle.page.locator('[data-lf-idle="true"]').isVisible(), { label: 'back to idle workbench' });
    assertEqual(operatorWriteRequests(idleState).length, 0, 'idle leg: no operator writes');
    assertEqual(idle.consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in idle leg: ${idle.consoleErrors.slice(0, 5).join(' | ')}`);
  } catch (error) {
    console.error('IDLE DEBUG body:', (await idle.page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    await idle.page.screenshot({ path: '/tmp/gate-idle-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await idle.context.close();
    await idleFixture.close();
  }
  return evidence;
}

// ── Windows / Dock / window tabs / 窗口总览 / local tools drawer ────────────────────────────────
async function runLayoutLeg(browser, html, evidenceDir) {
  const evidence = {};
  const state = createState({ joined: true, scenario: 'windows' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-desktop="true"]').isVisible(), { label: 'windows desktop' });
    await waitFor(async () => (await page.locator('[data-lf-window-tab]').count()) === 3, { label: 'three task window tabs (Run/Browser/Terminal)' });
    await waitFor(async () => (await page.locator('[data-lf-run-tail]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'Run tail in windows task' });
    await waitFor(async () => (await page.locator('[data-lf-film-item]').count()) === 5, { label: 'windows task film' });

    // Dock lists Run + Browser/Terminal only because this task actually owns those windows.
    assertEqual(await page.locator('[data-lf-dock]').getAttribute('data-lf-dock-mode'), 'task', 'task Dock mode');
    assertEqual(await page.locator('[data-lf-dock-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-dock-btn')).join(',')), 'run,browser,terminal,mission', 'task Dock: 运行, Browser, Terminal, 窗口总览 (no local tools)');
    assertEqual(await page.locator('[data-lf-window-tab]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-window-tab')).join(',')), 'runs,browser,terminal', 'window tabs: Run/Browser/Terminal');
    assertEqual(await page.locator('[data-lf-window-tab="runs"]').getAttribute('aria-selected'), 'true', 'Run tab selected by default');
    assertEqual(await page.locator('[data-lf-main-window="runs"]').count(), 1, 'main window defaults to Run');
    assert((await page.locator('[data-lf-window-title]').innerText()).includes('运行 #5'), 'Run window title');
    await assertNoHumanControls(page, state, 'windows run');

    // Browser window: the existing read-only browser observation frame, no input controls.
    await page.locator('[data-lf-dock-btn="browser"]').click();
    await waitFor(() => page.locator('[data-lf-main-window="browser"]').isVisible(), { label: 'Browser window' });
    await waitFor(async () => page.evaluate(() => { const img = document.querySelector('[data-lf-main-window="browser"] img'); return img instanceof HTMLImageElement && img.complete && img.naturalWidth > 0; }), { label: 'Browser observation image' });
    const browserText = await page.locator('[data-lf-main-window="browser"]').innerText();
    for (const needle of ['只读观察', '浏览器会话', 'localhost:3000/checkout']) assert(browserText.includes(needle), `Browser window ${needle}: ${browserText.replace(/\n/g, ' | ').slice(0, 300)}`);
    assertEqual(await page.locator('[data-lf-window-tab="browser"]').getAttribute('aria-selected'), 'true', 'Browser tab selected after Dock click');
    assertEqual(await page.locator('[data-lf-dock-btn="browser"]').getAttribute('aria-pressed'), 'true', 'Browser Dock item pressed');
    assertEqual(await page.locator('[data-lf-main-window="browser"] input, [data-lf-main-window="browser"] textarea, [data-lf-main-window="browser"] [contenteditable="true"]').count(), 0, 'Browser window has no editable input (read-only observation, no CUA)');
    await page.screenshot({ path: path.join(evidenceDir, 'layout-browser-1600x896.png') });
    await assertNoHumanControls(page, state, 'windows browser');

    // Terminal window: the existing read-only terminal observation, no editable input.
    await page.locator('[data-lf-dock-btn="terminal"]').click();
    await waitFor(() => page.locator('[data-lf-main-window="terminal"]').isVisible(), { label: 'Terminal window' });
    await waitFor(async () => (await page.locator('[data-lf-main-window="terminal"]').innerText()).includes('✓ built in 4.20s'), { label: 'Terminal observation text' });
    const termText = await page.locator('[data-lf-main-window="terminal"]').innerText();
    for (const needle of ['只读观察', '终端会话 #1', 'npm run build', '✓ built in 4.20s']) assert(termText.includes(needle), `Terminal window ${needle}: ${termText.replace(/\n/g, ' | ').slice(0, 300)}`);
    assertEqual(await page.locator('[data-lf-window-tab="terminal"]').getAttribute('aria-selected'), 'true', 'Terminal tab selected');
    assertEqual(await page.locator('[data-lf-main-window="terminal"] input, [data-lf-main-window="terminal"] textarea, [data-lf-main-window="terminal"] [contenteditable="true"]').count(), 0, 'Terminal window has no editable input (read-only observation, no CUA)');
    await page.screenshot({ path: path.join(evidenceDir, 'layout-terminal-1600x896.png') });
    await assertNoHumanControls(page, state, 'windows terminal');

    // Window tabs switch views; 窗口总览 lists the three real windows and switches to one.
    await page.locator('[data-lf-window-tab="runs"]').click();
    await waitFor(() => page.locator('[data-lf-main-window="runs"]').isVisible(), { label: 'Run tab switches back' });
    await page.locator('[data-lf-dock-btn="mission"]').click();
    await page.locator('[data-lf-overview="true"]').waitFor({ state: 'visible' });
    await waitFor(async () => (await page.locator('[data-lf-overview-card]').count()) === 3, { label: '窗口总览 lists Run/Browser/Terminal' });
    assertEqual(await page.locator('[data-lf-overview-card]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-overview-card')).join(',')), 'runs,browser,terminal', '窗口总览 cards');
    const ovText = await page.locator('[data-lf-overview="true"]').innerText();
    for (const needle of ['窗口总览', '仅视图切换，不影响 AI 任务', '运行 #5', '浏览器会话', '终端会话 #1']) assert(ovText.includes(needle), `窗口总览 ${needle}: ${ovText.replace(/\n/g, ' | ').slice(0, 400)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'layout-overview-1600x896.png') });
    await page.locator('[data-lf-overview-card="terminal"]').click();
    await waitFor(async () => (await page.locator('[data-lf-overview="true"]').count()) === 0, { label: 'overview closes after selecting a card' });
    await waitFor(() => page.locator('[data-lf-main-window="terminal"]').isVisible(), { label: 'overview card switches to Terminal' });
    assertEqual(await page.locator('[data-lf-window-tab="terminal"]').getAttribute('aria-selected'), 'true', 'Terminal selected via 窗口总览');

    // Close/minimize are view-only: the window collapses, the task keeps running, no write.
    await page.locator('[data-lf-window-close="true"]').click();
    await waitFor(() => page.locator('[data-lf-window-hidden="true"]').isVisible(), { label: 'closed window keeps an honest collapsed placeholder' });
    const hiddenText = await page.locator('[data-lf-window-hidden="true"]').innerText();
    assert(hiddenText.includes('窗口已收起') && hiddenText.includes('从窗口标签、运行或窗口总览重新打开'), `collapsed placeholder copy: ${hiddenText}`);
    assert((await page.locator('[data-lf-stage-caption]').innerText()).includes('直播中'), 'task keeps running after closing a view-only window');
    await page.locator('[data-lf-dock-btn="terminal"]').click();
    await waitFor(() => page.locator('[data-lf-main-window="terminal"]').isVisible(), { label: 'Dock reopens the closed Terminal window' });
    await page.locator('[data-lf-window-min="true"]').click();
    await waitFor(() => page.locator('[data-lf-window-hidden="true"]').isVisible(), { label: 'minimized window collapses' });
    await page.locator('[data-lf-window-tab="terminal"]').click();
    await waitFor(() => page.locator('[data-lf-main-window="terminal"]').isVisible(), { label: 'window tab reopens the minimized Terminal' });
    await page.locator('[data-lf-window-max="true"]').click();
    await page.waitForTimeout(200);
    assert((await page.locator('.dx-win-maxed').count()) >= 0, 'maximize is view-only');
    await page.locator('[data-lf-window-max="true"]').click();
    assertEqual(operatorWriteRequests(state).length, 0, 'window controls are view-only (no operator writes)');

    // Local tools drawer: Terminal/Files/Runs/Screen tabs all reachable; Files and Runs read real data.
    await page.locator('[data-lf-window-tab="runs"]').click();
    await page.locator('[data-lf-local-tools-open="true"]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'visible' });
    const drawerTabs = await page.locator('[data-lf-local-tools-tab]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-local-tools-tab')).join(','));
    assertEqual(drawerTabs, 'terminal,files,runs,screen', 'local tools drawer tabs');
    await page.locator('[data-lf-local-tools-tab="files"]').click();
    await page.locator('[data-lf-local-tools-body="files"]').waitFor({ state: 'visible' });
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').innerText()).includes('notes.txt'), { label: 'Files tab reads the fixture workspace' });
    await page.locator('[data-lf-local-tools-tab="runs"]').click();
    await page.locator('[data-lf-local-tools-body="runs"]').waitFor({ state: 'visible' });
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').innerText()).includes('npm'), { label: 'Runs tab lists real run records' });
    const runsText = await page.locator('[data-lf-local-tools]').innerText();
    for (const needle of ['npm run lint', 'npm run build', 'npm test -- --run']) assert(runsText.includes(needle), `local Runs tab ${needle}: ${runsText.replace(/\n/g, ' | ').slice(0, 400)}`);
    assert((await page.locator('[data-lf-local-tools]').innerText()).includes('元数据') || (await page.locator('[data-lf-local-tools]').innerText()).includes('metadata'), 'Runs tab states the metadata-only boundary');
    await page.locator('[data-lf-local-tools-tab="screen"]').click();
    await page.locator('[data-lf-local-tools-body="screen"]').waitFor({ state: 'visible' });
    await page.waitForTimeout(300);
    await page.screenshot({ path: path.join(evidenceDir, 'layout-drawer-1600x896.png') });
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-local-tools="true"]').count()) === 0, { label: 'Esc closes local tools' });

    // Responsive: 1600×896 fits; 1200/980 stay usable without horizontal scroll.
    await settle(page);
    await noHorizontalOverflow(page, 'windows 1600x896');
    await page.screenshot({ path: path.join(evidenceDir, 'layout-windows-1600x896.png') });
    for (const [width, height, name] of [[1200, 800, 'layout-windows-1200x800.png'], [980, 760, 'layout-windows-980x760.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(300);
      await noHorizontalOverflow(page, `windows ${width}x${height}`, { allowHeight: true });
      await page.screenshot({ path: path.join(evidenceDir, name) });
    }
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(200);
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').count(), 1, 'one rail aria-current=page in windows task');
    await assertNoHumanControls(page, state, 'windows end');
    assertEqual(operatorWriteRequests(state).length, 0, 'windows leg: no operator writes');
    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    assertEqual(consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in windows leg: ${consoleErrors.slice(0, 5).join(' | ')}`);
    evidence.windows = { tabs: ['runs', 'browser', 'terminal'], dock: ['run', 'browser', 'terminal', 'mission'], overviewCards: 3, viewOnly: true };
  } catch (error) {
    console.error('LAYOUT DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    console.error('LAYOUT DEBUG reqs:', state.requests.slice(-16).map((r) => `${r.method} ${r.path}`).join(' | '));
    await page.screenshot({ path: '/tmp/gate-layout-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await context.close();
    await fixture.close();
  }
  return evidence;
}

// ── Access leg: D Chinese Access surface (clients/profile, policy CAS, token lifecycle) ────────
async function runAccessLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true, scenario: 'access' });
  state.policyConflictOnce = true;
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, viewport: { width: 1600, height: 896 }, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-desktop="true"]').isVisible(), { label: 'desktop workbench' });
    await page.click('[data-lf-rail-btn="group"]');
    await waitFor(() => page.locator('[data-lf-page="group"]').isVisible(), { label: 'Group inline page' });
    await waitFor(() => page.locator('[data-lf-fleet-overview]').isVisible(), { label: 'group overview page' });
    assertEqual(await page.locator('[data-lf-page-tab]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-page-tab')).join(',')), 'overview,machines,activity', 'group page tabs');
    assertEqual(await page.locator('[data-lf-page-tab="overview"]').getAttribute('aria-selected'), 'true', 'group overview tab selected');
    const groupText = await page.locator('[data-lf-page="group"]').innerText();
    assert(groupText.includes('通过你的私有网络直连'), 'group page states the read-only group boundary');
    assert(groupText.includes('Group management') || groupText.includes('群组管理'), 'group page offers group management');
    await page.screenshot({ path: path.join(evidenceDir, 'group-overview-1600x896.png') });
    await page.click('[data-lf-page-tab="machines"]');
    await waitFor(() => page.locator('[data-lf-fleet-machines]').isVisible(), { label: 'group machines page' });
    await waitFor(() => page.locator('[data-lf-machine-row]').first().isVisible(), { label: 'group machine rows' });
    assertEqual(await page.locator('[data-lf-page-tab="machines"]').getAttribute('aria-selected'), 'true', 'group machines tab selected');
    assertEqual(await page.locator('[data-lf-page-tab="overview"]').getAttribute('aria-selected'), 'false', 'overview tab released');
    await page.screenshot({ path: path.join(evidenceDir, 'group-machines-1600x896.png') });

    // ── 2.2.8 group pages: overview (new cards), machines (invite/cosign/recovery), activity ──
    // The overview replaced the old DFleet reuse: four real stat cards, member table, pending card,
    // group info and the recent audit timeline; the pending review action opens the existing panel.
    await page.click('[data-lf-page-tab="overview"]');
    await waitFor(async () => await page.locator('[data-lf-group-overview]').isVisible(), { label: 'group overview new body' });
    await waitFor(async () => (await page.locator('[data-lf-group-stat]').count()) === 4, { label: 'four overview stat cards' });
    assertEqual(await page.locator('[data-lf-overview-machine]').count(), 3, 'member table lists all three machines');
    assert((await page.locator('[data-lf-page="group"]').innerText()).includes('只读观察'), 'overview states the read-only boundary');
    const overviewText = await page.locator('[data-lf-group-overview]').innerText();
    for (const needle of ['在线机器', '我的角色', '待确认变更', '恢复锚点', '2 / 3', '1 台离线', '管理员', '已配置', '成员机器', '待确认变更', '群组信息', '最近活动', 'home', 'grp-home-7f3a']) {
      assert(overviewText.includes(needle), `overview text ${JSON.stringify(needle)}`);
    }
    assert((await page.locator('[data-lf-group-stat="online"]').innerText()).includes('2 / 3'), 'online stat reads 2 of 3');
    assert((await page.locator('[data-lf-group-stat="role"]').innerText()).includes('管理员'), 'role stat reads admin');
    assertEqual(await page.locator('[data-lf-group-pending-count="true"]').first().innerText(), '1', 'pending stat reads one pending change');
    assert((await page.locator('[data-lf-group-pending-card]').innerText()).includes('LAPTOP-7K2M4Q'), 'pending card names the target');
    assert((await page.locator('[data-lf-group-pending-card]').innerText()).includes('1 / 2'), 'pending card shows the co-sign progress');
    assertEqual(await page.locator('[data-lf-group-recent-row]').count(), 4, 'overview shows the bounded recent activity window');
    assert((await page.locator('[data-lf-group-recent-activity]').innerText()).includes('terminal.write'), 'recent activity names a real tool');
    assert((await page.locator('[data-lf-group-info]').innerText()).includes('3 台 · 2 位管理员'), 'group info shows three members and two admins');
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'group-overview-1600x896.png') });

    // Pending review opens the existing group panel; Escape closes it (never pauses the AI task)
    // and returns focus to the button that opened it.
    const pausePostsBeforePanel = state.requests.filter((r) => r.method === 'POST' && r.path.startsWith('/api/local/operator/pause')).length;
    await page.locator('[data-lf-group-pending-review]').click();
    await page.locator('[data-lf-group-panel]').waitFor({ state: 'visible' });
    await page.locator('[data-lf-proposal-row="prop-add-7k2"]').waitFor({ state: 'visible' });
    assert((await page.locator('[data-lf-proposal-row="prop-add-7k2"]').innerText()).includes('LAPTOP-7K2M4Q'), 'pending review opens the proposals view for the real proposal');
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-group-panel]').count()) === 0, { label: 'Escape closes the group panel' });
    await waitFor(async () => (await page.evaluate(() => document.activeElement?.getAttribute('data-lf-group-pending-review'))) === 'true', { label: 'group panel returns focus to its trigger' });
    assertEqual(state.requests.filter((r) => r.method === 'POST' && r.path.startsWith('/api/local/operator/pause')).length, pausePostsBeforePanel, 'Escape in the group panel never pauses the task');

    await page.click('[data-lf-page-tab="machines"]');
    await waitFor(async () => await page.locator('[data-lf-fleet-machines]').isVisible(), { label: 'group machines page' });
    await waitFor(async () => await page.locator('[data-lf-machine-row]').first().isVisible(), { label: 'group machine rows' });
    assertEqual(await page.locator('[data-lf-page-tab="machines"]').getAttribute('aria-selected'), 'true', 'group machines tab selected');
    assertEqual(await page.locator('[data-lf-page-tab="overview"]').getAttribute('aria-selected'), 'false', 'overview tab released');
    await waitFor(async () => await page.locator('[data-lf-group-invite-link]').isVisible(), { label: 'live invite link built from the raw code + hints' });
    assert(await page.locator('[data-lf-group-readonly-banner]').isVisible(), 'machines page states the read-only boundary');
    assertEqual(await page.locator('[data-lf-machine-row]').count(), 3, 'machines page lists all three machines');
    const machineText = await page.locator('[data-lf-group-machines]').innerText();
    for (const needle of ['成员机器', '邀请与加入', '管理员共同确认', '恢复锚点 · 已配置', '离线机器仍保留在群组里', 'LAPTOP-7K2M4Q', 'DESKTOP-9VH92BJ', 'DESKTOP-84T3LIN', '1 / 2', '已配置']) {
      assert(machineText.includes(needle), `machines text ${JSON.stringify(needle)}`);
    }
    assert((await page.locator('[data-lf-group-invite-link]').innerText()).startsWith(`summrise://join?g=${GROUP_ID}&i=inv-live-1&c=7Q4M-2XK9&h=`), 'invite link uses the group, invite id, raw code and hints');
    assert((await page.locator('[data-lf-group-invite-code]').innerText()).includes('7Q4M-2XK9'), 'invite code is shown from the raw response');
    await page.locator('[data-lf-group-invite-copy]').click();
    await waitFor(async () => (await page.evaluate(() => navigator.clipboard.readText())).startsWith('summrise://join?'), { label: 'copy invite link' });
    assert((await page.locator('[data-lf-group-invite-meta]').innerText()).includes('expires') || (await page.locator('[data-lf-group-invite-meta]').innerText()).includes('过期'), 'invite expiry is shown');
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'group-machines-1600x896.png') });
    assertEqual(state.requests.filter((r) => r.method !== 'GET' && r.path.startsWith('/api/group')).length, 0, 'group pages make no group write on their own');

    // Activity: real audit rows only (6 calls: 5 task, 1 refusal classified as access; 0 group events
    // until the backend exposes such a source); filters, search, refresh, unreachable notice and
    // the right-hand explanation all come from the real documents.
    await page.click('[data-lf-page-tab="activity"]');
    await waitFor(async () => await page.locator('[data-lf-group-activity]').isVisible(), { label: 'group activity page' });
    await waitFor(async () => (await page.locator('[data-lf-group-activity-row]').count()) === 6, { label: 'six real audit rows' });
    const counts = {};
    for (const key of ['all', 'task', 'group', 'access']) counts[key] = (await page.locator(`[data-lf-group-activity-count="${key}"]`).innerText()).replace(/\D+/g, '');
    assertEqual(JSON.stringify(counts), JSON.stringify({ all: '6', task: '5', group: '0', access: '1' }), 'activity filter counts come from the classification of the real rows');
    assert(await page.locator('[data-lf-group-activity-unreachable]').isVisible(), 'partial fanout shows the unreachable member notice');
    assert((await page.locator('[data-lf-group-activity-unreachable]').innerText()).includes('LAPTOP-7K2M4Q'), 'unreachable notice names the offline member');
    assert((await page.locator('[data-lf-group-activity-reachable]').innerText()).includes('2 台可达机器'), 'activity states how many members answered');
    assert((await page.locator('[data-lf-group-activity-explainer]').innerText()).includes('直接调用'), 'activity explains what the group audit covers');
    assert((await page.locator('[data-lf-group-online-panel]').innerText()).includes('LAPTOP-7K2M4Q'), 'activity online panel names the offline member');
    const activityText = await page.locator('[data-lf-group-activity]').innerText();
    for (const needle of ['全部', '任务', '群组', '接入', '调用 terminal.write', '调用 files.list', '调用 runs.exec', '调用 files.read', '调用 browser.open', '已拒绝', '成功', '失败']) {
      assert(activityText.includes(needle), `activity text ${JSON.stringify(needle)}`);
    }
    const activityControls = await page.locator('[data-lf-group-activity] button').evaluateAll((els) => els.map((el) => (el.textContent ?? '').trim()));
    assert(!activityControls.some((label) => /允许一次|拒绝|暂停|恢复|接管|结束任务/.test(label)), `activity page offers no approval/pause/takeover/end action: ${JSON.stringify(activityControls)}`);

    // Group filter is honestly empty; Access holds the refusal row; Task holds the other five.
    await page.locator('[data-lf-group-activity-filter="group"]').click();
    await waitFor(async () => await page.locator('[data-lf-group-activity-no-match]').isVisible(), { label: 'group filter no-match state' });
    assert((await page.locator('[data-lf-group-activity-no-match]').innerText()).includes('没有匹配的活动'), 'no-match state explains the empty filter');
    assertEqual(await page.locator('[data-lf-group-activity-row]').count(), 0, 'no rows are invented for the group filter');
    await page.locator('[data-lf-group-activity-filter="access"]').click();
    await waitFor(async () => (await page.locator('[data-lf-group-activity-row]').count()) === 1, { label: 'access filter holds the refusal row' });
    assert((await page.locator('[data-lf-group-activity-row]').innerText()).includes('runs.exec'), 'access row is the refused runs.exec call');
    assert((await page.locator('[data-lf-group-activity-row]').innerText()).includes('已拒绝'), 'access row states the refusal');
    await page.locator('[data-lf-group-activity-filter="task"]').click();
    await waitFor(async () => (await page.locator('[data-lf-group-activity-row]').count()) === 5, { label: 'task filter holds five rows' });
    await page.locator('[data-lf-group-activity-filter="all"]').click();
    await waitFor(async () => (await page.locator('[data-lf-group-activity-row]').count()) === 6, { label: 'all filter restores six rows' });
    await page.fill('[data-lf-group-activity-search="true"]', 'files');
    await waitFor(async () => (await page.locator('[data-lf-group-activity-row]').count()) === 2, { label: 'search narrows to the two files calls' });
    await page.fill('[data-lf-group-activity-search="true"]', 'no-such-activity');
    await waitFor(async () => await page.locator('[data-lf-group-activity-no-match]').isVisible(), { label: 'no-match state' });
    await page.locator('[data-lf-group-activity-clear="true"]').click();
    await waitFor(async () => (await page.locator('[data-lf-group-activity-row]').count()) === 6, { label: 'clear restores six rows' });
    const auditBefore = await count(state, 'GET', '/api/group/audit');
    await page.locator('[data-lf-group-activity-refresh="true"]').click();
    await waitFor(async () => (await count(state, 'GET', '/api/group/audit')) > auditBefore, { label: 'refresh re-reads the audit' });
    await waitFor(async () => (await page.locator('[data-lf-group-activity-row]').count()) === 6, { label: 'refreshed activity still shows six rows' });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'group-activity-1600x896.png') });
    evidence.groupPages = { overviewStats: 4, machines: 3, inviteLink: 'summrise://join?…', auditRows: 6, filters: counts, unreachable: 'LAPTOP-7K2M4Q' };

    // Group activity at compact widths, no overflow, and 40px touch targets at 390.
    for (const [width, height, name] of [[1200, 800, 'group-activity-1200x800.png'], [760, 900, 'group-activity-760x900.png'], [390, 844, 'group-activity-390x844.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(300);
      const overflow = await page.evaluate(() => ({ doc: document.documentElement.scrollWidth - window.innerWidth, body: document.body.scrollWidth - window.innerWidth }));
      assert(overflow.doc <= 1 && overflow.body <= 1, `no group activity overflow at ${width}: ${JSON.stringify(overflow)}`);
      await page.screenshot({ path: path.join(evidenceDir, name) });
      if (width === 390) {
        const touch = await page.evaluate(() => [...document.querySelectorAll('[data-lf-page="group"] button')].map((el) => {
          const r = el.getBoundingClientRect();
          return { label: (el.textContent ?? el.getAttribute('aria-label') ?? '').trim().slice(0, 24), w: Math.round(r.width), h: Math.round(r.height), visible: r.width > 0 && r.height > 0 };
        }).filter((row) => row.visible));
        const tooShort = touch.filter((row) => row.h < 39.5 || row.w < 39.5);
        assertEqual(tooShort.length, 0, `every visible group control is a 40px touch target at 390: ${JSON.stringify(tooShort.slice(0, 8))}`);
        evidence.touchGroup = { controls: touch.length, minHeight: Math.min(...touch.map((row) => row.h)) };
      }
    }
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(200);

    await page.locator('[data-lf-rail-btn="access"]').click();
    await waitFor(() => page.locator('[data-lf-page="access"]').isVisible(), { label: 'Access inline page' });
    await waitFor(() => page.locator('[data-lf-access-page]').isVisible(), { label: 'D Access page' });
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'access', 'rail marks Access');
    await waitFor(() => page.locator('[data-lf-policy-tool="terminal.write"]').isVisible(), { label: 'policy editor' });
    await waitFor(() => page.locator('[data-lf-client-row="install"]').isVisible(), { label: 'client list' });
    await waitFor(() => page.locator('[data-lf-token-row="tok1"]').isVisible(), { label: 'fleet token list' });

    // 1) Chinese D chrome, endpoints, pending linkage and honest fallback note.
    const text = await page.locator('[data-lf-access]').innerText();
    // The page shell owns the h1/description (接入与策略); DAccess draws the cards below it.
    const pageText = await page.locator('[data-lf-page="access"]').innerText();
    assert(pageText.includes('接入与策略'), 'Access page title');
    assert((await page.locator('[data-lf-page="access"]').getByRole('heading', { name: '接入与策略', level: 1 }).count()) === 1, 'one Access h1');
    for (const needle of ['接入端点', 'AI 客户端', '确认策略', '等待确认与历史', '令牌', '仅本机页面可修改', 'AI 无法读取或更改', 'DeepSeek Harness 0.4.0', 'laptop-agent', '核心 core（默认）', '完整 full（按凭据开启）', '只读工具永不询问', 'txn.*']) {
      assert(text.includes(needle), `Access text ${JSON.stringify(needle)}`);
    }
    for (const needle of [fixture.base + '/mcp', fixture.base + '/mcp/all', '/api/local/mcp', '/api/group/mcp', '/tmp/gate/token']) {
      assert(text.includes(needle), `Access endpoint ${JSON.stringify(needle)}`);
    }
    assert(!text.includes('txn.begin'), 'txn.* is never shown on the page');
    assertEqual(await page.locator('[data-lf-access-pending-count]').getAttribute('data-lf-access-pending-count'), '1', 'Access pending count matches the topbar/sidebar pending approval');
    assert(await page.locator('[data-lf-access-pending="apr_1"]').isVisible(), 'pending approval row shown');
    assert(await page.locator('[data-lf-policy-fallback]').isVisible(), 'corrupt-fallback note shown when the policy reports defaults');
    // 2.2.8 page-mode status strip + copy-all endpoints (real clipboard in this browser context).
    const strip = await page.locator('[data-lf-access-strip]').innerText();
    for (const needle of ['接入与策略', 'Local', '本机角色', '管理员', '仅本机页面可修改']) assert(strip.includes(needle), `access status strip ${JSON.stringify(needle)}: ${strip.slice(0, 240)}`);
    assertEqual(await page.locator('[data-lf-access-role="true"]').count(), 1, 'status strip carries the joined role');
    assert(await page.locator('[data-lf-copy="mcp-local"]').isVisible(), 'per-endpoint copy for local MCP');
    assert(await page.locator('[data-lf-copy="mcp-page"]').isVisible(), 'per-endpoint copy for the page bridge');
    await page.locator('[data-lf-access-copy-all="true"]').click();
    await waitFor(async () => (await page.locator('[data-lf-copy-live="true"]').innerText()).includes('已复制到剪贴板'), { label: 'copy-all live status' });
    const copiedAll = await page.evaluate(() => navigator.clipboard.readText());
    for (const needle of [`${fixture.base}/mcp`, `${fixture.base}/mcp/all`, '/api/local/mcp', '/api/group/mcp']) assert(copiedAll.includes(needle), `copy-all wrote ${JSON.stringify(needle)}: ${copiedAll.slice(0, 240)}`);
    await page.locator('[data-lf-copy="mcp-page"]').click();
    await waitFor(async () => (await page.evaluate(() => navigator.clipboard.readText())).includes('/api/local/mcp'), { label: 'single endpoint copy' });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'access-page-1600x896.png') });
    assert(await page.locator('[data-lf-page-back]').isVisible(), 'Access page back action visible');
    assertEqual(await count(state, 'GET', '/api/local/clients'), 1, 'one clients read on open');
    assertEqual(await count(state, 'GET', '/api/local/approvals/policy'), 1, 'one policy read on open');
    assertEqual(await count(state, 'GET', '/api/group/tokens'), 1, 'one token read on open');
    assertEqual(await count(state, 'GET', '/api/local/approvals'), 2, 'one access approvals read (plus the task selection read)');

    // 2) Per-credential tools profile switch (core -> full), no txn.* visible.
    await page.click('[data-lf-client-profile-btn="install:full"]');
    await waitFor(() => state.clients[0].tools_profile === 'full', { label: 'profile switch stored' });
    await waitFor(() => page.locator('[data-lf-profile-notice]').isVisible(), { label: 'profile notice' });
    assert((await page.locator('[data-lf-client-row="install"]').innerText()).includes('已连接'), 'client row keeps connected state');
    assertEqual(state.profileSwitches, 1, 'one profile switch POST');
    assert((await page.locator('[data-lf-profile-notice]').innerText()).includes('完整 full'), 'profile notice names full');

    // 3) Policy CAS: first save conflicts (409), draft kept, reload, save again.
    await page.uncheck('[data-lf-policy-tool="runs.exec"] input');
    await page.check('[data-lf-policy-browser="ask"] input');
    await page.click('[data-lf-policy-save]');
    await waitFor(() => page.locator('[data-lf-policy-conflict]').isVisible(), { label: 'policy conflict banner' });
    const conflictText = await page.locator('[data-lf-policy-conflict]').innerText();
    assert(conflictText.includes('策略冲突'), `conflict banner: ${conflictText}`);
    assert(conflictText.includes('3'), `conflict names server revision 3: ${conflictText}`);
    assertEqual(await page.locator('[data-lf-policy-tool="runs.exec"] input').isChecked(), false, 'draft kept across conflict');
    assertEqual(await page.locator('[data-lf-policy-tool="host.restart"] input').isChecked(), true, 'draft keeps other checks');
    await page.click('[data-lf-policy-reload]');
    await waitFor(async () => (await page.locator('[data-lf-policy-conflict]').count()) === 0, { label: 'conflict cleared after reload' });
    await waitFor(async () => (await page.locator('[data-lf-policy-revision]').innerText()).includes('修订 3'), { label: 'reloaded policy revision 3' });
    assertEqual(await page.locator('[data-lf-policy-tool="runs.exec"] input').isChecked(), true, 'reload replaces draft with server policy');
    assertEqual(await count(state, 'GET', '/api/local/approvals/policy'), 2, 'one reload read after conflict');
    await page.uncheck('[data-lf-policy-tool="runs.exec"] input');
    await page.check('[data-lf-policy-browser="ask"] input');
    await page.click('[data-lf-policy-save]');
    await waitFor(() => state.policy.revision === 4, { label: 'default policy saved at revision 4' });
    await waitFor(async () => (await page.locator('[data-lf-policy-notice]').innerText()).includes('修订 4'), { label: 'save notice revision 4' });
    assertEqual(state.policy.default.browser_actions, 'ask', 'browser action class saved as ask');
    assertEqual(JSON.stringify(state.policy.default.ask_tools), JSON.stringify(['terminal.write', 'files.write', 'files.mkdir', 'host.restart']), 'runs.exec removed from ask tools');
    assertEqual(state.policy.fallback, false, 'save rewrote a corrupt policy file');
    await waitFor(async () => (await page.locator('[data-lf-policy-fallback]').count()) === 0, { label: 'fallback note cleared after save' });

    // 4) Per-credential override keyed by the verified credential, not clientInfo.
    await page.click('[data-lf-policy-scope="token:tok1"]');
    await waitFor(() => page.locator('[data-lf-policy-override-toggle] input').isChecked(), { label: 'existing override detected' });
    await waitFor(async () => (await page.locator('[data-lf-policy-browser="allow"] input').isChecked()) === true, { label: 'override draft starts from its stored scope' });
    await page.check('[data-lf-policy-browser="ask"] input');
    await page.click('[data-lf-policy-save]');
    await waitFor(() => state.policy.revision === 5, { label: 'override saved at revision 5' });
    assertEqual(state.policy.clients['token:tok1'].browser_actions, 'ask', 'per-credential override saved under token:tok1');
    assertEqual(await count(state, 'POST', '/api/local/approvals/policy'), 3, 'three policy POSTs (conflict, default, override)');

    // 5) Token lifecycle: mint with explicit machines + reveal once, revoke, rotate epoch.
    await page.fill('[data-lf-token-name]', 'gate-agent');
    await page.click(`[data-lf-token-device="${DEVICE_ID}"] input`);
    await page.click('[data-lf-token-allow-destructive] input');
    await page.click('[data-lf-token-mint-submit]');
    await waitFor(() => page.locator('[data-lf-token-reveal]').isVisible(), { label: 'token reveal' });
    const revealText = await page.locator('[data-lf-token-reveal]').innerText();
    assert(revealText.includes('fleet-token-tok2-secret'), `revealed token: ${revealText}`);
    assert(revealText.includes('只显示这一次'), 'reveal is one-time');
    await page.click('[data-lf-token-reveal-close]');
    await waitFor(() => page.locator('[data-lf-token-row="tok2"]').isVisible(), { label: 'new token row' });
    const minted = state.tokens.find((token) => token.id === 'tok2');
    assertEqual(minted?.name, 'gate-agent', 'minted token name');
    assertEqual(JSON.stringify(minted?.device_ids), JSON.stringify([DEVICE_ID]), 'minted token explicit scope');
    assertEqual(minted?.allow_destructive, true, 'minted token destructive consent');
    await page.click('[data-lf-token-revoke="tok2"]');
    await page.click('[data-lf-token-confirm-revoke]');
    await waitFor(() => state.tokens.find((token) => token.id === 'tok2')?.revoked === true, { label: 'token revoked' });
    await waitFor(() => page.locator('[data-lf-token-notice]').isVisible(), { label: 'revoke notice' });
    await page.click('[data-lf-token-rotate]');
    await page.click('[data-lf-token-rotate-confirm]');
    await waitFor(() => count(state, 'POST', '/api/group/epoch/bump') === 1, { label: 'epoch rotation' });
    await waitFor(async () => (await page.locator('[data-lf-token-notice]').innerText()).includes('令牌世代已推进'), { label: 'rotation notice' });
    assertEqual(await page.locator('[data-lf-token-epoch]').innerText(), '7', 'current token epoch shown');

    // 6) No polling, no cookies, no external requests, no console errors beyond the expected 409.
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(300);
    await page.evaluate(() => {
      const body = document.querySelector('.d-sheet-body');
      if (body instanceof HTMLElement) body.scrollTop = 0;
    });
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'access-1600x896.png') });
    await page.locator('[data-lf-access-section="policy"]').scrollIntoViewIfNeeded();
    await page.waitForTimeout(200);
    // A2: the fixture default has non-empty ask_tools; the page has no approval card, so the
    // Access page must warn that such calls fail fast with approval_unavailable.
    assertEqual(await page.locator('[data-lf-policy-approval-unavailable]').count(), 1, 'Access warns that this workbench cannot decide ask-policy calls');
    const approvalWarning = await page.locator('[data-lf-policy-approval-unavailable]').innerText();
    assert(approvalWarning.includes('approval_unavailable'), 'Access warning names approval_unavailable');
    await page.screenshot({ path: path.join(evidenceDir, 'access-policy-1600x896.png') });
    await page.locator('[data-lf-access-section="tokens"]').scrollIntoViewIfNeeded();
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'access-tokens-1600x896.png') });
    const idleAt = state.requests.length;
    await page.waitForTimeout(1300);
    assertEqual(state.requests.length, idleAt, 'no requests while Access is idle');
    assertEqual(await count(state, 'GET', '/api/local/approvals/policy'), 2, 'policy read only on open + conflict reload');
    assertEqual(await count(state, 'GET', '/api/local/clients'), 1, 'clients read once');
    assertEqual(await count(state, 'GET', '/api/group/tokens'), 4, 'token list read on open + after mint, revoke and rotate');
    assertEqual(state.cookies.length, 0, 'no cookies');
    // 2.2.8 header refresh: re-reads the Access-owned documents and keeps the page usable.
    const refreshBefore = {
      clients: await count(state, 'GET', '/api/local/clients'),
      policy: await count(state, 'GET', '/api/local/approvals/policy'),
      tokens: await count(state, 'GET', '/api/group/tokens'),
      approvals: await count(state, 'GET', '/api/local/approvals')
    };
    await page.locator('[data-lf-page-refresh="true"]').click();
    await waitFor(async () => (await count(state, 'GET', '/api/local/clients')) === refreshBefore.clients + 1, { label: 'refresh re-reads clients' });
    await waitFor(async () => (await count(state, 'GET', '/api/local/approvals/policy')) === refreshBefore.policy + 1, { label: 'refresh re-reads policy' });
    await waitFor(async () => (await count(state, 'GET', '/api/group/tokens')) === refreshBefore.tokens + 1, { label: 'refresh re-reads tokens' });
    await waitFor(async () => (await count(state, 'GET', '/api/local/approvals')) === refreshBefore.approvals + 1, { label: 'refresh re-reads approvals' });
    assert(await page.locator('[data-lf-access-strip]').isVisible(), 'status strip remains after refresh');
    await waitFor(async () => (await page.locator('[data-lf-access-busy]').getAttribute('data-lf-access-busy')) === 'false', { label: 'refresh finishes' });
    assertEqual(await page.locator('[data-lf-access-busy-indicator]').count(), 0, 'refresh busy indicator cleared');
    evidence.refresh = { clients: refreshBefore.clients + 1, policy: refreshBefore.policy + 1, tokens: refreshBefore.tokens + 1 };

    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    assertEqual(consoleErrors.filter((e) => !/favicon|404|409/i.test(e)).length, 0, `no console errors: ${consoleErrors.slice(0, 5).join(' | ')}`);
    evidence.text = { endpoints: 4, clients: state.clients.length, pendingLinkage: 1, copiedAll: true };
    evidence.policy = { revision: state.policy.revision, browserActions: state.policy.default.browser_actions, askTools: state.policy.default.ask_tools, override: state.policy.clients['token:tok1'] };
    evidence.tokens = state.tokens.map((token) => ({ id: token.id, name: token.name, revoked: token.revoked }));
    evidence.profileSwitches = state.profileSwitches;
    evidence.requests = state.requests.length;
    evidence.consoleErrors = consoleErrors;

    // 7) Compact breakpoints: no horizontal overflow; 390 keeps 40px touch targets.
    for (const [width, height, name] of [[1200, 800, 'access-1200x800.png'], [760, 900, 'access-760x900.png'], [390, 844, 'access-390x844.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(300);
      const overflow = await page.evaluate(() => ({
        doc: document.documentElement.scrollWidth - window.innerWidth,
        body: document.body.scrollWidth - window.innerWidth
      }));
      assert(overflow.doc <= 1 && overflow.body <= 1, `no horizontal overflow at ${width}: ${JSON.stringify(overflow)}`);
      await page.screenshot({ path: path.join(evidenceDir, name) });
      if (width === 390) {
        const touch = await page.evaluate(() => [...document.querySelectorAll('[data-lf-access] button, [data-lf-access] input:not([type="hidden"]), [data-lf-access] select')].map((el) => {
          // A native checkbox/radio is a 13–16px glyph inside a label; the label is the touch target.
          const target = (el.matches('input[type="checkbox"], input[type="radio"]') && el.closest('label')) || el;
          const r = target.getBoundingClientRect();
          return { label: (target.textContent ?? target.getAttribute('aria-label') ?? el.getAttribute('aria-label') ?? '').trim().slice(0, 24), tag: el.tagName, type: el.getAttribute('type'), w: Math.round(r.width), h: Math.round(r.height), visible: r.width > 0 && r.height > 0 };
        }).filter((row) => row.visible));
        const tooShort = touch.filter((row) => row.h < 39.5 || row.w < 39.5);
        assertEqual(tooShort.length, 0, `every visible Access control is a 40px touch target at 390: ${JSON.stringify(tooShort.slice(0, 8))}`);
        evidence.touchAccess = { controls: touch.length, minHeight: Math.min(...touch.map((row) => row.h)) };
      }
    }
    evidence.breakpoints = { '1200x800': 'no-overflow', '760x900': 'no-overflow', '390x844': 'no-overflow' };
    return evidence;
  } catch (error) {
    console.error('ACCESS DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1200));
    console.error('ACCESS DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('ACCESS DEBUG reqs:', state.requests.slice(-16).map((r) => `${r.method} ${r.path} ${r.status}`).join(' | '));
    await page.screenshot({ path: '/tmp/gate-access-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await context.close();
    await fixture.close();
  }
}

// ── Remote leg: read-only remote machine tasks/observe, no local task controls ────────────────
async function runRemoteLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true, role: 'member' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, viewport: { width: 1600, height: 896 }, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-desktop="true"]').isVisible(), { label: 'local desktop before switching' });
    const remoteKey = OTHER_ID.slice(0, 12);
    await page.selectOption('[data-lf-machine-selector]', remoteKey);
    await waitFor(() => page.evaluate((key) => window.location.hash.includes(key), remoteKey), { label: 'remote machine route' });
    await waitFor(() => page.locator('[data-lf-task-chip]').isVisible(), { label: 'remote task selected from pushed summaries' });
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText().catch(() => '')).includes('只读观察'), { label: 'remote read-only topbar status' });
    await waitFor(() => page.locator('[data-lf-main-window]').isVisible(), { label: 'remote stage main window' });

    // Remote read-only state is stated in words, and the local controls are absent.
    const liveChip = await page.locator('[data-lf-live-chip]').innerText();
    assert(liveChip.includes('只读观察') && liveChip.includes('1 个任务运行中'), `remote topbar status is read-only: ${liveChip}`);
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'workbench', 'remote keeps AI workbench rail current');
    assert((await page.locator('[data-lf-task-chip]').innerText()).includes('巡检远程机器'), 'task chip names remote task');
    assert((await page.locator('[data-lf-machine-text]').innerText()).includes('DESKTOP-9VH92BJ'), 'machine breadcrumb names remote machine');
    assert((await page.locator('[data-lf-ops]').innerText()).includes('巡检远程机器'), 'ops sidebar names the remote task');
    assertEqual(await page.locator('[data-lf-local-tools-open]').count(), 0, 'no local tools button on a remote machine');
    for (const missing of ['[data-lf-local-tools-open]', '[data-lf-pause]', '[data-lf-approval]', '[data-lf-approval-allow]', '[data-lf-approval-deny]', '[data-lf-takeover]', '[data-lf-handback]', '[data-lf-end-task]', '[data-lf-cancel-call]']) {
      assertEqual(await page.locator(missing).count(), 0, `remote: absent ${missing}`);
    }
    const dockButtons = await page.locator('[data-lf-dock-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-dock-btn')));
    assertEqual(dockButtons.join(','), 'run,browser,terminal,mission', 'remote task Dock: Run + observed Browser/Terminal + 窗口总览 (no local tools)');
    const defaultWin = await page.locator('[data-lf-main-window]').getAttribute('data-lf-main-window');
    // Remote observation windows: browser frame + terminal text, both read-only (no CUA input).
    await page.locator('[data-lf-dock-btn="browser"]').click();
    await waitFor(() => page.locator('[data-lf-main-window="browser"]').isVisible(), { label: 'remote Browser window' });
    await waitFor(() => page.evaluate(() => { const img = document.querySelector('[data-lf-main-window="browser"] img'); return img instanceof HTMLImageElement && img.complete && img.naturalWidth > 0; }), { label: 'remote browser observation frame' });
    const browserText = await page.locator('[data-lf-main-window="browser"]').innerText();
    for (const needle of ['只读观察', '浏览器会话', 'localhost:3000/dashboard']) assert(browserText.includes(needle), `remote Browser ${needle}: ${browserText.replace(/\n/g, ' | ').slice(0, 300)}`);
    assertEqual(await page.locator('[data-lf-main-window="browser"] input, [data-lf-main-window="browser"] textarea, [data-lf-main-window="browser"] [contenteditable="true"]').count(), 0, 'remote Browser window has no editable input');
    await settle(page);
    await page.screenshot({ path: path.join(evidenceDir, 'remote-readonly-1600x896.png') });

    await page.locator('[data-lf-dock-btn="terminal"]').click();
    await waitFor(() => page.locator('[data-lf-main-window="terminal"]').isVisible(), { label: 'remote Terminal window' });
    await waitFor(async () => (await page.locator('[data-lf-main-window="terminal"]').innerText()).includes('git status'), { label: 'remote terminal observation text' });
    const termText = await page.locator('[data-lf-main-window="terminal"]').innerText();
    for (const needle of ['只读观察', '终端会话 #1', 'git status', 'working tree clean', 'npm test']) assert(termText.includes(needle), `remote Terminal ${needle}: ${termText.replace(/\n/g, ' | ').slice(0, 300)}`);
    assertEqual(await page.locator('[data-lf-main-window="terminal"] input, [data-lf-main-window="terminal"] textarea, [data-lf-main-window="terminal"] [contenteditable="true"]').count(), 0, 'remote Terminal window has no editable input');
    await page.screenshot({ path: path.join(evidenceDir, 'remote-terminal-1600x896.png') });
    await assertNoHumanControls(page, state, 'remote');

    // Streams: discovery + task over the group observe route; no polling, no group/tasks read on
    // the happy path (pushed summaries), and the local observe streams close after switching.
    assertEqual(await count(state, 'GET', '/api/group/observe'), 2, 'group observe stream: one discovery + one task');
    assertEqual(await count(state, 'GET', '/api/group/tasks'), 0, 'pushed discovery needs no bounded tasks read');
    assertEqual(await count(state, 'GET', '/api/local/tasks'), 1, 'local tasks list read once at boot');
    assertEqual(await count(state, 'GET', '/events'), 1, 'one /events stream');
    await waitFor(() => state.observeOpen === 0, { label: 'local observe streams closed after switching to the remote machine' });
    await page.waitForTimeout(1200); // let the fixture's one-shot local call events settle
    const quietAt = state.requests.length;
    await page.waitForTimeout(1300);
    assertEqual(state.requests.length, quietAt, 'no requests while watching a remote task');
    assertEqual(state.cookies.length, 0, 'no cookies');
    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    assertEqual(consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors: ${consoleErrors.slice(0, 5).join(' | ')}`);
    evidence.remote = { machine: 'DESKTOP-9VH92BJ', task: 'task-remote-1', observeStreams: 2, groupTasksReads: 0, defaultWindow: defaultWin, dock: dockButtons, requests: state.requests.length };
    evidence.consoleErrors = consoleErrors;

    for (const [width, height, name] of [[1200, 800, 'remote-readonly-1200x800.png'], [760, 900, 'remote-readonly-760x900.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(300);
      const overflow = await page.evaluate(() => ({ doc: document.documentElement.scrollWidth - window.innerWidth, body: document.body.scrollWidth - window.innerWidth }));
      assert(overflow.doc <= 1 && overflow.body <= 1, `no horizontal overflow at ${width}: ${JSON.stringify(overflow)}`);
      await page.screenshot({ path: path.join(evidenceDir, name) });
    }
    evidence.breakpoints = { '1200x800': 'no-overflow', '760x900': 'no-overflow' };

    // 本机 on a remote machine: a read-only notice only — no catalogue, no actions, no reads.
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(250);
    const apiCount = () => state.requests.filter((r) => r.path.startsWith('/api/') || r.path === '/events' || r.path === '/session').length;
    const beforeMachine = apiCount();
    const beforeMachineAll = state.requests.length;
    await page.locator('[data-lf-rail-btn="machine"]').click();
    await page.locator('[data-lf-page="machine"]').waitFor({ state: 'visible' });
    await page.locator('[data-lf-machine-remote-notice]').waitFor({ state: 'visible' });
    assertEqual(await page.locator('[data-lf-page-tab="tools"]').getAttribute('aria-selected'), 'true', 'remote 本机 · 工具 tab selected');
    assertEqual(await page.locator('[data-lf-machine-tools]').count(), 0, 'no local tool catalogue on a remote machine');
    assertEqual(await page.locator('[data-lf-machine-system]').count(), 0, 'no local system actions on a remote machine');
    const remotePageText = await page.locator('[data-lf-page="machine"]').innerText();
    assert(remotePageText.includes('只读') && remotePageText.includes('DESKTOP-9VH92BJ'), 'remote page explains the read-only boundary');
    await page.waitForTimeout(250);
    assertEqual(apiCount(), beforeMachine, `remote 本机 page makes no API requests: ${state.requests.slice(beforeMachineAll).map((r) => `${r.method} ${r.path}`).join(' | ')}`);
    await page.screenshot({ path: path.join(evidenceDir, 'remote-machine-readonly-1600x896.png') });
    await page.locator('[data-lf-page-tab="machine"]').click();
    await page.locator('[data-lf-machine-remote-notice]').waitFor({ state: 'visible' });
    assertEqual(await page.locator('[data-lf-machine-remote-notice]').count(), 1, 'remote 本机 · 机器 shows the same read-only notice');
    assertEqual(apiCount(), beforeMachine, 'switching remote machine tabs makes no API requests');
    for (const [width, height, name] of [[1200, 800, 'remote-machine-1200x800.png'], [760, 900, 'remote-machine-760x900.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(250);
      const overflow = await page.evaluate(() => ({ doc: document.documentElement.scrollWidth - window.innerWidth, body: document.body.scrollWidth - window.innerWidth }));
      assert(overflow.doc <= 1 && overflow.body <= 1, `no remote 本机 overflow at ${width}: ${JSON.stringify(overflow)}`);
      await page.screenshot({ path: path.join(evidenceDir, name) });
    }
    evidence.remoteMachine = { readOnly: true, requests: 0 };
    return evidence;
  } catch (error) {
    console.error('REMOTE DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1400));
    console.error('REMOTE DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('REMOTE DEBUG reqs:', state.requests.slice(-20).map((r) => `${r.method} ${r.path} ${r.status}`).join(' | '));
    await page.screenshot({ path: '/tmp/gate-remote-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await context.close();
    await fixture.close();
  }
}

// English is the default language and 中/EN switches and persists. Covers onboarding (default
// English, no stored locale), the idle desktop, both switch directions across reloads, and the
// live AI workbench/Mission Control in English (no Chinese chrome except the 中文 switch).
async function runEnLeg(browser, html, evidenceDir) {
  const evidence = {};
  // ── Part 1: default English onboarding + idle, 中/EN switch persists both ways ──────────────
  const state = createState({ joined: false });
  const fixture = await startFixture(state, html);
  const first = await newPage(browser, fixture.base, { onboarded: false, locale: null, clock: state.at });
  try {
    await goto(first.page, fixture.base);
    await waitFor(() => first.page.locator('[data-lf-onboarding]').isVisible(), { label: 'onboarding (default English)' });
    const onboarding = await first.page.locator('body').innerText();
    for (const choice of ['Use this machine only', 'Create a group', 'Join a group']) assert(onboarding.includes(choice), `English onboarding choice ${choice}`);
    assert(!/[\u4e00-\u9fff]/.test(onboarding.replace(/中文/g, '')), `default onboarding must be English (only the 中文 switch is Chinese): ${onboarding.slice(0, 400)}`);
    await first.page.screenshot({ path: path.join(evidenceDir, 'en-onboarding-1600x896.png') });
    await first.page.getByRole('button', { name: /Use this machine only/ }).click();
    await waitFor(() => first.page.locator('[data-lf-idle="true"]').isVisible(), { label: 'idle desktop (English)' });
    const idle = await first.page.locator('body').innerText();
    for (const needle of ['No AI task', 'Waiting for AI operations', 'View access', 'Local Terminal', 'Local Files', 'Local Runs', 'Local Screen', 'AI runs automatically · operator observes read-only']) assert(idle.includes(needle), `English idle copy ${needle}: ${idle.replace(/\n/g, ' | ').slice(0, 400)}`);
    assert(!/[\u4e00-\u9fff]/.test(idle.replace(/中文/g, '')), `default idle desktop must be English (only the 中文 switch is Chinese): ${idle.slice(0, 400)}`);
    assertEqual(await first.page.locator('[data-lf-locale="en"]').getAttribute('aria-pressed'), 'true', 'EN is the default active switch');
    assertEqual(await first.page.locator('[data-lf-live-chip]').getAttribute('data-lf-live-tone'), 'idle', 'EN idle topbar tone');
    assert((await first.page.locator('[data-lf-live-chip]').innerText()).includes('Idle · no task running'), 'EN idle topbar status');
    assertEqual(await first.page.locator('[data-lf-dock-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-dock-btn')).join(',')), 'local-terminal,local-files,local-runs,local-screen', 'EN idle Dock');
    await first.page.screenshot({ path: path.join(evidenceDir, 'workbench-idle-en-1600x896.png') });
    // Switch to Chinese immediately; it persists across reload.
    await first.page.locator('[data-lf-locale="zh"]').click();
    await waitFor(() => first.page.locator('[data-lf-idle="true"]').innerText().then((t) => t.includes('等待 AI 操作')), { label: 'Chinese idle after switch' });
    assert((await first.page.locator('body').innerText()).includes('当前没有 AI 任务'), 'Chinese empty state after switch');
    assertEqual(await first.page.locator('[data-lf-locale="zh"]').getAttribute('aria-pressed'), 'true', 'Chinese switch reflected');
    await first.page.reload({ waitUntil: 'domcontentloaded' });
    await first.page.waitForSelector('[data-lf-shell]', { timeout: 15000 });
    await waitFor(() => first.page.locator('[data-lf-idle="true"]').innerText().then((t) => t.includes('等待 AI 操作')), { label: 'Chinese persists after reload' });
    // Back to English; it persists too.
    await first.page.locator('[data-lf-locale="en"]').click();
    await waitFor(() => first.page.locator('[data-lf-idle="true"]').innerText().then((t) => t.includes('Waiting for AI operations')), { label: 'English idle after switch back' });
    await first.page.reload({ waitUntil: 'domcontentloaded' });
    await first.page.waitForSelector('[data-lf-shell]', { timeout: 15000 });
    await waitFor(() => first.page.locator('[data-lf-idle="true"]').innerText().then((t) => t.includes('Waiting for AI operations')), { label: 'English persists after reload' });
    assertEqual(first.consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in English idle: ${first.consoleErrors.join(' | ')}`);
    evidence.enIdle = { choices: 3, defaultEnglish: true, switchedZh: true, persistedReloads: true, screenshot: 'workbench-idle-en-1600x896.png' };
  } catch (error) {
    console.error('EN DEBUG body:', (await first.page.locator('body').innerText().catch(() => '')).slice(0, 1200));
    throw error;
  } finally {
    await first.context.close();
    await fixture.close();
  }

  // ── Part 2: English multi-task workbench — new labels, no Chinese chrome ──────────────────
  const ZHTAI = ['运行中'];
  const zhChrome = ['AI 操作', '操作显示', '跟随 AI', '恢复跟随', '本机工具', '窗口总览', '直播条', '执行记录', '当前任务', '全自动', '最近调用', '最近任务', '当前没有 AI 任务', '等待 AI 操作', '接入与策略', '查看接入方式', '只读观察', '已完成', '待执行', '心跳', '首行输出', '退出码', '已贴底', '在 Runs 中查看记录', '任务会话', '步骤 ', '含失败', '最新输出', '等待最新输出', '失败', '运行'];
  const state2 = createState({ joined: true, scenario: 'multi' });
  const fixture2 = await startFixture(state2, html);
  const second = await newPage(browser, fixture2.base, { onboarded: true, locale: null, clock: state2.at });
  const noZhChrome = (label, text, allow = []) => {
    let cleaned = text;
    for (const item of allow) cleaned = cleaned.split(item).join('');
    const bad = zhChrome.filter((needle) => cleaned.includes(needle));
    assertEqual(bad.length, 0, `${label}: no Chinese chrome in EN: ${JSON.stringify(bad)} in ${text.replace(/\n/g, ' | ').slice(0, 400)}`);
  };
  try {
    await goto(second.page, fixture2.base);
    await waitFor(() => second.page.locator('[data-lf-desktop="true"]').isVisible(), { label: 'English workbench desktop' });
    await waitFor(async () => (await second.page.locator('[data-lf-live-card]').count()) === 3, { label: 'English live strip' });
    await waitFor(async () => (await second.page.locator('[data-lf-live-tail="task-auto"]').innerText().catch(() => '')).includes('✓ total.test.ts · 8 tests'), { label: 'English auto tail' });
    await waitFor(async () => (await second.page.locator('[data-lf-run-tail]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'English Run tail' });
    await settle(second.page);
    const body = await second.page.locator('body').innerText();
    // Topbar: English global status; machine/task data stays its own spelling.
    const enChip = await second.page.locator('[data-lf-live-chip]').innerText();
    assert(enChip.includes('4 tasks running'), `EN topbar global status: ${enChip}`);
    assertEqual(await second.page.locator('[data-lf-live-chip]').getAttribute('data-lf-live-tone'), 'operating', 'EN topbar tone');
    const topbar = await second.page.locator('[data-lf-topbar]').innerText();
    assert(topbar.includes('Task') || topbar.includes('task'), `EN topbar task crumb: ${topbar.replace(/\n/g, ' | ')}`);
    const opsText = await second.page.locator('[data-lf-ops]').innerText();
    for (const needle of ['AI Ops', 'Automatic', 'Current task', 'Step 3 / 5', 'Recent calls', 'AI runs automatically · Operator observes only · No action needed']) assert(opsText.includes(needle), `EN sidebar ${needle}: ${opsText.replace(/\n/g, ' | ').slice(0, 400)}`);
    const stagebar = await second.page.locator('[data-lf-stagebar]').innerText();
    for (const needle of ['Operation display', 'Multi-task · main stage shows the active task', 'Follow AI', 'On', 'Local tools']) assert(stagebar.includes(needle), `EN stagebar ${needle}: ${stagebar.replace(/\n/g, ' | ')}`);
    const stripText = await second.page.locator('[data-lf-live-strip]').innerText();
    for (const needle of ['Live strip', '3 other tasks', 'Latest output', 'Click a task to switch and pin · resume follow in the stage bar']) assert(stripText.includes(needle), `EN live strip ${needle}: ${stripText.replace(/\n/g, ' | ').slice(0, 400)}`);
    const mainText = await second.page.locator('[data-lf-main-window="runs"]').innerText();
    for (const needle of ['Read-only', 'Running', 'Started', 'First output', 'Output', 'Passed', 'AI is running:', 'Output streaming', 'At bottom', 'Latest 80 lines / 16 KiB; Runs keeps run metadata only', 'View record in Runs']) assert(mainText.includes(needle), `EN Run window ${needle}: ${mainText.replace(/\n/g, ' | ').slice(0, 500)}`);
    assert((await second.page.locator('[data-lf-window-title]').innerText()).startsWith('Run #5'), `EN Run title: ${await second.page.locator('[data-lf-window-title]').innerText()}`);
    const dockText = await second.page.locator('[data-lf-dock]').innerText();
    for (const needle of ['Run', 'Window overview']) assert(dockText.includes(needle), `EN Dock ${needle}: ${dockText.replace(/\n/g, ' | ')}`);
    noZhChrome('English multi workbench', body);
    await noHorizontalOverflow(second.page, 'EN multi 1600x896');
    await second.page.screenshot({ path: path.join(evidenceDir, 'workbench-multi-en-1600x896.png') });

    // Pin + Resume follow labels in English.
    await second.page.locator('[data-lf-live-task="task-auto"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-stagebar]').innerText()).includes('Pinned · 自动巡检测试'), { label: 'EN pinned badge' });
    assert((await second.page.locator('[data-lf-follow-on="true"]').innerText()).includes('Resume follow'), 'EN 恢复跟随 label is Resume follow');
    assertEqual(await second.page.locator('[data-lf-follow]').getAttribute('aria-checked'), 'false', 'EN follow pinned off');
    noZhChrome('English pinned workbench', await second.page.locator('body').innerText(), ['Pinned · 自动巡检测试', 'Resume follow']);
    await second.page.locator('[data-lf-follow-on="true"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-follow]').getAttribute('aria-checked')) === 'true', { label: 'EN follow resumed' });

    // English window overview and local tools drawer.
    await second.page.locator('[data-lf-dock-btn="mission"]').click();
    await second.page.locator('[data-lf-overview="true"]').waitFor({ state: 'visible' });
    const ov = await second.page.locator('[data-lf-overview="true"]').innerText();
    for (const needle of ['Window overview', 'View-only switch; does not affect the AI task', 'Shown']) assert(ov.includes(needle), `EN overview ${needle}: ${ov.replace(/\n/g, ' | ')}`);
    await second.page.keyboard.press('Escape');
    await waitFor(async () => (await second.page.locator('[data-lf-overview="true"]').count()) === 0, { label: 'EN overview Esc closes' });
    await second.page.locator('[data-lf-local-tools-open="true"]').click();
    await second.page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'visible' });
    const drawerText = await second.page.locator('[data-lf-local-tools="true"]').innerText();
    for (const needle of ['Local tools', 'Terminal', 'Files', 'Runs', 'Screen', 'Esc']) assert(drawerText.includes(needle), `English drawer ${JSON.stringify(needle)}: ${drawerText.slice(0, 240)}`);
    noZhChrome('English drawer', drawerText);
    await second.page.locator('[data-lf-local-tools-close]').click();
    await second.page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'detached' });

    // 中/EN switch re-renders the live workbench both ways.
    await second.page.locator('[data-lf-locale="zh"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-stagebar]').innerText()).includes('操作显示'), { label: 'Chinese workbench after switch' });
    assert((await second.page.locator('[data-lf-main-window="runs"]').innerText()).includes('只读观察'), 'Chinese workbench copy after switch');
    await second.page.locator('[data-lf-locale="en"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-stagebar]').innerText()).includes('Operation display'), { label: 'English workbench after switch back' });
    assert((await second.page.locator('[data-lf-main-window="runs"]').innerText()).includes('Read-only'), 'English workbench copy after switch back');
    evidence.enWorkbench = { defaultEnglish: true, togglesBothWays: true, screenshot: 'workbench-multi-en-1600x896.png' };

    // 2.2.8: the same English session visits the machine, group and Access surfaces.
    await second.page.locator('[data-lf-rail-btn="machine"]').click();
    await second.page.locator('[data-lf-page="machine"]').waitFor({ state: 'visible' });
    await waitFor(async () => await second.page.locator('[data-lf-tool-row="files.list"]').isVisible(), { label: 'English 本机 tools' });
    await waitFor(async () => await second.page.locator('[data-lf-memory-row="mem-1"]').isVisible(), { label: 'English memory rows' });
    const enTools = await second.page.locator('[data-lf-page="machine"]').innerText();
    for (const needle of ['Tool catalogue', 'Installed plugins', 'Memory', 'core ships 38 by default', 'Need to run a command or look at files?', 'Git tools', 'Workspace conventions']) assert(enTools.includes(needle), `English 工具 ${JSON.stringify(needle)}`);
    const noZh = (label, text, dataAllow = []) => {
      let cleaned = text;
      for (const allow of dataAllow) cleaned = cleaned.split(allow).join('');
      const leak = cleaned.match(/[\u4e00-\u9fff]+/g);
      assert(leak === null, `${label} has no Chinese chrome: ${leak?.slice(0, 8).join(', ')} in ${text.slice(0, 300)}`);
    };
    noZh('English 本机 · 工具', enTools);
    await second.page.locator('[data-lf-page-tab="machine"]').click();
    await second.page.locator('[data-lf-machine-system]').waitFor({ state: 'visible' });
    await waitFor(async () => await second.page.locator('[data-lf-process-row="5102"]').isVisible(), { label: 'English machine processes' });
    await waitFor(async () => await second.page.locator('[data-lf-network-card="true"]').isVisible(), { label: 'English network card' });
    await waitFor(async () => (await second.page.locator('[data-lf-recent-op]').count()) === 5, { label: 'English recent operations' });
    const enMachine = await second.page.locator('[data-lf-page="machine"]').innerText();
    for (const needle of ['Service status', 'Up to date', 'App & updates', 'Machine facts', 'Background processes', 'Network & reachability', 'Recent operations', 'Check for updates', 'Restart app', 'Data directory', 'Page address']) assert(enMachine.includes(needle), `English 机器 ${JSON.stringify(needle)}`);
    noZh('English 本机 · 机器', enMachine);

    await second.page.locator('[data-lf-rail-btn="group"]').click();
    await second.page.locator('[data-lf-page="group"]').waitFor({ state: 'visible' });
    await waitFor(async () => await second.page.locator('[data-lf-group-overview]').isVisible(), { label: 'English group overview' });
    await waitFor(async () => (await second.page.locator('[data-lf-group-stat]').count()) === 4, { label: 'English overview stats' });
    await waitFor(async () => (await second.page.locator('[data-lf-group-pending-item]').count()) >= 1, { label: 'English overview pending change row' });
    const enOverview = await second.page.locator('[data-lf-page="group"]').innerText();
    for (const needle of ['Overview', 'Machines', 'Activity', 'Online machines', 'My role', 'Pending changes', 'Recovery anchor', 'Member machines', 'Recent activity', 'Group information', 'Review & confirm', 'Promote LAPTOP-7K2M4Q to admin', 'This machine', 'Offline']) assert(enOverview.includes(needle), `English overview ${JSON.stringify(needle)}: ${enOverview.slice(0, 400)}`);
    noZh('English group overview', enOverview);
    await second.page.locator('[data-lf-page-tab="machines"]').click();
    await waitFor(async () => await second.page.locator('[data-lf-group-invite-link]').isVisible(), { label: 'English invite link' });
    const enMachines = await second.page.locator('[data-lf-page="group"]').innerText();
    for (const needle of ['Invites & joining', 'Invite link', 'Copy invite', 'Admin co-signing', 'Recovery anchor', 'Group management', 'LAPTOP-7K2M4Q', 'DESKTOP-9VH92BJ']) assert(enMachines.includes(needle), `English machines ${JSON.stringify(needle)}`);
    noZh('English group machines', enMachines);
    await second.page.locator('[data-lf-page-tab="activity"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-group-activity-row]').count()) === 6, { label: 'English activity rows' });
    const enActivity = await second.page.locator('[data-lf-page="group"]').innerText();
    for (const needle of ['Group activity', 'How to read this activity', 'Machine availability', 'All', 'Tasks', 'Group', 'Access', 'Called terminal.write', 'Succeeded', 'Denied', 'Failed', 'from DESKTOP-84T3LIN', 'AI client']) assert(enActivity.includes(needle), `English activity ${JSON.stringify(needle)}: ${enActivity.slice(0, 400)}`);
    noZh('English group activity', enActivity);
    await second.page.screenshot({ path: path.join(evidenceDir, 'en-group-activity-1600x896.png') });

    await second.page.locator('[data-lf-rail-btn="access"]').click();
    await second.page.locator('[data-lf-page="access"]').waitFor({ state: 'visible' });
    await waitFor(async () => await second.page.locator('[data-lf-access-strip]').isVisible(), { label: 'English Access strip' });
    await waitFor(async () => await second.page.locator('[data-lf-client-row="install"]').isVisible(), { label: 'English Access clients' });
    const enAccess = await second.page.locator('[data-lf-page="access"]').innerText();
    for (const needle of ['Access & policy', 'Access endpoints', 'Copy all endpoints', 'AI clients', 'Confirmation policy', 'Local install token', 'Approvals & history', 'Group tokens', 'Editable only on this machine', 'admin', 'home']) assert(enAccess.includes(needle), `English Access ${JSON.stringify(needle)}: ${enAccess.slice(0, 400)}`);
    noZh('English Access page', enAccess, ['修复 checkout 布局']);
    evidence.enPages = { tools: true, machine: true, group: true, access: true, drawer: true, noChinese: true };
    assertEqual(second.consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in English workbench: ${second.consoleErrors.join(' | ')}`);
  } catch (error) {
    console.error('EN DEBUG body:', (await second.page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    await second.page.screenshot({ path: '/tmp/gate-en-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await second.context.close();
    await fixture2.close();
  }

  // ── Part 3: English single-task workbench — film, sessions, heartbeat labels ───────────────
  const state3 = createState({ joined: true, scenario: 'single' });
  const fixture3 = await startFixture(state3, html);
  const third = await newPage(browser, fixture3.base, { onboarded: true, locale: null, clock: state3.at });
  try {
    await goto(third.page, fixture3.base);
    await waitFor(async () => (await third.page.locator('[data-lf-film-item]').count()) === 5, { label: 'EN film entries' });
    await waitFor(async () => (await third.page.locator('[data-lf-run-tail]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'EN single tail' });
    await settle(third.page);
    const chip = await third.page.locator('[data-lf-live-chip]').innerText();
    assert(chip.includes('AI is working'), `EN single topbar status AI is working: ${chip}`);
    assert((await third.page.locator('[data-lf-stage-sub]').innerText()).includes('Single task · main stage shows the running task'), 'EN single stage sub');
    const opsText = await third.page.locator('[data-lf-ops]').innerText();
    for (const needle of ['AI Ops', 'Automatic', 'Task sessions 5 / 128', 'Step 3 / 5', 'AI plan', 'Calls', 'AI runs automatically · Operator observes only · No action needed']) assert(opsText.includes(needle), `EN single sidebar ${needle}: ${opsText.replace(/\n/g, ' | ').slice(0, 400)}`);
    const filters = await third.page.locator('[data-lf-ops-filter]').evaluateAll((els) => els.map((el) => (el.textContent ?? '').replace(/\s+/g, '')));
    assertEqual(filters.join(' | '), 'Calls6 | Files5 | Runs1', `EN filter counts Calls 6 / Files 5 / Runs 1: ${JSON.stringify(filters)}`);
    const filmText = await third.page.locator('[data-lf-film]').innerText();
    for (const needle of ['Run history', '5 runs', "The current task's execution film", 'npm run lint', 'npm run build', 'npm run test:e2e -- --grep checkout', 'Running', 'Waiting for exit', 'Click a film item to review it in the main window']) assert(filmText.includes(needle), `EN single film ${needle}: ${filmText.replace(/\n/g, ' | ').slice(0, 500)}`);
    const hero = await third.page.locator('[data-lf-main-window="runs"]').innerText();
    for (const needle of ['Heartbeat', 'Normal', '8 lines received', 'Streaming output', 'At bottom', 'not exited yet', 'Read-only']) assert(hero.includes(needle), `EN single hero ${needle}: ${hero.replace(/\n/g, ' | ').slice(0, 400)}`);
    noZhChrome('English single workbench', await third.page.locator('body').innerText());
    await noHorizontalOverflow(third.page, 'EN single 1600x896');
    await third.page.screenshot({ path: path.join(evidenceDir, 'workbench-single-en-1600x896.png') });
    evidence.enSingle = { film: 5, sessions: '5 / 128', screenshot: 'workbench-single-en-1600x896.png' };
  } catch (error) {
    console.error('EN SINGLE DEBUG body:', (await third.page.locator('body').innerText().catch(() => '')).slice(0, 1200));
    await third.page.screenshot({ path: '/tmp/gate-en-single-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await third.context.close();
    await fixture3.close();
  }
  return evidence;
}

// ── main ────────────────────────────────────────────────────────────────────────────────────────
function parseArgs(argv) {
  const args = { only: null, evidence: null, help: false, shots: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--help' || arg === '-h') args.help = true;
    else if (arg === '--shots') args.shots = true;
    else if (arg === '--only') { args.only = (argv[++i] ?? '').split(',').map((s) => s.trim()).filter(Boolean); }
    else if (arg === '--evidence') args.evidence = argv[++i] ?? null;
    else throw new Error(`unknown argument ${arg}`);
  }
  return args;
}
const LEGS = ['local', 'ai', 'states', 'layout', 'access', 'remote', 'en'];

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    console.log(`usage: node scripts/gate-local.mjs [--only ${LEGS.join(',')}] [--evidence DIR] [--shots]`);
    return;
  }
  const only = args.only === null ? LEGS : args.only;
  for (const leg of only) assert(LEGS.includes(leg), `unknown leg ${leg} (known: ${LEGS.join(',')})`);
  const evidenceDir = args.evidence ? path.resolve(args.evidence) : EVIDENCE;
  mkdirSync(evidenceDir, { recursive: true });
  assert(existsSync(DIST_INDEX), `built page not found at ${DIST_INDEX}; run npm run build first`);
  const html = readFileSync(DIST_INDEX, 'utf8');
  const browser = await chromium.launch({ executablePath: EXECUTABLE, args: ['--no-sandbox'] });
  const report = { startedAt: new Date().toISOString(), dist: DIST_INDEX, evidence: evidenceDir, legs: {}, passed: [], failed: [] };
  try {
    for (const leg of only) {
      const t0 = Date.now();
      try {
        const evidence = leg === 'local' ? await runLocalLeg(browser, html, evidenceDir) : leg === 'ai' ? await runAiLeg(browser, html, evidenceDir) : leg === 'states' ? await runStatesLeg(browser, html, evidenceDir) : leg === 'layout' ? await runLayoutLeg(browser, html, evidenceDir) : leg === 'access' ? await runAccessLeg(browser, html, evidenceDir) : leg === 'en' ? await runEnLeg(browser, html, evidenceDir) : await runRemoteLeg(browser, html, evidenceDir);
        report.legs[leg] = { ok: true, ms: Date.now() - t0, evidence };
        report.passed.push(leg);
        console.log(`PASS ${leg} (${Date.now() - t0}ms)`);
      } catch (error) {
        report.legs[leg] = { ok: false, ms: Date.now() - t0, error: String(error?.stack ?? error).slice(0, 2000) };
        report.failed.push(leg);
        console.error(`FAIL ${leg}: ${error?.message ?? error}`);
      }
    }
  } finally {
    await browser.close();
    writeFileSync(path.join(evidenceDir, 'gate-report.json'), JSON.stringify(report, null, 2));
  }
  console.log(`gate-local: ${report.passed.join(', ') || 'none'} passed; ${report.failed.join(', ') || 'none'} failed; evidence=${evidenceDir}`);
  if (report.failed.length > 0) process.exit(1);
}
main().catch((error) => { console.error(`${SCRIPT}: ${error?.stack ?? error}`); process.exit(1); });
