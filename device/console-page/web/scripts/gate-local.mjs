#!/usr/bin/env node
// gate-local.mjs — the D-workbench local-origin real-browser gate.
//
// The page is the committed `dist/index.html` served on this machine's loopback fixture with no
// sign-in, no operator token and no operator cookie. It proves the Option D workbench (board-1
// default): exact 1600×896 frame geometry/palette/fonts, the demo AI task from the fixture
// backend (5 steps, pending `terminal.write` approval, observation frames over
// `/api/local/observe`), real approval/pause/takeover/handback/end/cancel wiring, the auto
// no-plan task wording, Mission Control, the empty no-task state and the retained onboarding /
// access panel entry points. Events come from one `/events` SSE and observation from one
// `/api/local/observe` SSE; the gate counts requests to prove the page never polls or re-reads
// after a successful action.
// The `layout` leg opens a task with Files, Runs and a Terminal session and proves the local
// multi-window desktop tiles them without overlap at 1600×896 (stacked) and 2560×1440 (three
// columns), including dragging a tiled window and filling the terminal view to its height.
//
// Usage: node scripts/gate-local.mjs [--only local,ai,layout] [--evidence DIR]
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
const HOSTNAME = 'DESKTOP-9VH92BJ';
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
function createState({ joined, role = 'admin' }) {
  const t = Date.now();
  const ttlMs = Number(process.env.GATE_APPROVAL_TTL_MS || 60_000);
  const demoCalls = () => [
    { trace: 'tr-1', task_id: 'task-demo', tool: 'browser.open', plan_step: 0, title: '打开 checkout 页面', args_summary: 'localhost:3000/checkout', state: 'done', started_at_ms: t - 9000, ended_at_ms: t - 8200, ms: 800 },
    { trace: 'tr-2', task_id: 'task-demo', tool: 'browser.eval', plan_step: 1, title: '填写卡号', args_summary: '#card-number · 测试卡号', state: 'done', started_at_ms: t - 8100, ended_at_ms: t - 7200, ms: 900 },
    { trace: 'tr-3', task_id: 'task-demo', tool: 'browser.eval', plan_step: 2, title: '点击 Pay 按钮', args_summary: '#pay-btn.click() · 等待页面响应', state: 'running', started_at_ms: t - 2000 },
    { trace: 'tr-4', task_id: 'task-demo', tool: 'terminal.write', plan_step: 3, title: '运行本地构建，再读取页面确认结果', args_summary: JSON.stringify({ text: 'npm run build', cwd: '~/summrise-product' }), state: 'waiting_approval', started_at_ms: t - 5000, session_id: 'sess-term-1', approval_id: 'apr_1' },
    { trace: 'tr-5', task_id: 'task-demo', tool: 'browser.screenshot', plan_step: 4, title: '验证结果页', args_summary: '确认支付结果', state: 'pending' }
  ];
  const demoTask = () => ({
    task_id: 'task-demo', title: '修复 checkout 布局', state: 'running', origin: 'api', plan: PLAN,
    started_at_ms: t - 41_000, updated_at_ms: t - 1000, last_activity_ms: t - 1000, paused: false, ai_detached: false, current_step: 2,
    sessions: [
      { session_id: 'sess-browser-1', kind: 'browser', tool: 'browser.open', state: 'running', started_at_ms: t - 9000 },
      { session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', state: 'waiting_approval', started_at_ms: t - 5000 }
    ],
    calls: demoCalls(),
    client: { name: 'claude-code', version: '1.0' }
  });
  const autoCalls = () => [
    { trace: 'tr-a1', task_id: 'task-auto', tool: 'terminal.write', title: '运行 echo ready', args_summary: 'echo ready', state: 'done', started_at_ms: t - 3500, ended_at_ms: t - 3100, ms: 400, session_id: 'sess-auto-term' },
    { trace: 'tr-a2', task_id: 'task-auto', tool: 'terminal.write', title: '运行 npm test', args_summary: 'npm test', state: 'running', started_at_ms: t - 1500, session_id: 'sess-auto-term' }
  ];
  const autoTask = () => ({
    task_id: 'task-auto', title: '自动巡检测试', state: 'running', origin: 'auto', plan: null,
    started_at_ms: t - 4000, updated_at_ms: t - 500, last_activity_ms: t - 500, paused: false, ai_detached: false, current_step: null,
    sessions: [{ session_id: 'sess-auto-term', kind: 'terminal', tool: 'terminal.write', state: 'running', started_at_ms: t - 3500 }],
    calls: autoCalls(),
    client: { name: 'summrise-auto', version: '1.0' }
  });
  return {
    joined,
    at: t,
    seq: 0,
    sse: new Set(),
    observe: new Set(),
    observeConnections: 0,
    observeOpen: 0,
    requests: [],
    cookies: [],
    mcpBodies: [],
    held: new Set(),
    demo: { calls: demoCalls(), approval: { approval_id: 'apr_1', task_id: 'task-demo', call: 'tr-4', tool: 'terminal.write', args_summary: JSON.stringify({ text: 'npm run build', cwd: '~/summrise-product' }), state: 'pending', created_at_ms: t - 800, expires_at_ms: t + ttlMs, session_id: 'sess-term-1', client: { name: 'claude-code', version: '1.0' } }, recent: [] },
    auto: { calls: autoCalls() },
    taskState: { 'task-demo': 'running', 'task-auto': 'running' },
    paused: { 'task-demo': false, 'task-auto': false },
    operatorPaused: false,
    takeover409: true,
    cancelled: new Set(),
    refusals: [],
    role,
    policy: {
      revision: 2,
      updated_at_ms: t - 5000,
      fallback: true,
      default: { ask_tools: ['terminal.write', 'runs.exec', 'files.write', 'files.mkdir', 'host.restart'], browser_actions: 'allow' },
      clients: { 'token:tok1': { ask_tools: ['terminal.write', 'runs.exec', 'files.write', 'files.mkdir', 'host.restart'], browser_actions: 'allow', label: 'laptop-agent' } }
    },
    clients: [
      { client_key: 'install', credential: { kind: 'install_token', id: 'install' }, label: 'DeepSeek Harness 0.4.0', client: { name: 'DeepSeek Harness', version: '0.4.0' }, connected: true, tools_profile: 'core', last_seen_ms: t - 2000, recent_task: { task_id: 'task-demo', title: '修复 checkout 布局', state: 'running' } },
      { client_key: 'token:tok1', credential: { kind: 'fleet_token', id: 'tok1' }, label: 'laptop-agent', client: null, connected: false, tools_profile: 'full', last_seen_ms: null, recent_task: null }
    ],
    tokens: [
      { id: 'tok1', name: 'laptop-agent', kind: 'fleet', device_ids: [DEVICE_ID, OTHER_ID], allow_destructive: true, created_ms: t - 90_000, expires_ms: null, revoked: false }
    ],
    tokenSeq: 1,
    // 2.2.8 machine pages: the real 2.2.8 memory store is the bare `[{id,text,tags}]` array; the
    // panel document gains service/install/update/events; one update check was recorded 2 min ago.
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
      full: { tools: ['forward.add', 'forward.remove', 'forward.list', 'monitor.add', 'monitor.remove', 'monitor.list', 'monitor.probe', 'monitor.status', 'plugins.add', 'plugins.remove', 'plugins.restart', 'plugins.list', 'plugins.inspect', 'plugins.logs', 'system.process_list', 'system.process_kill', 'system.net_test', 'journal.get', 'journal.read', 'journal.day', 'host.restart', 'browser.shutdown', 'txn.begin'] }
    },
    clients: state.clients
  };
}

function remoteTaskOf(state) {
  return {
    task_id: 'task-remote-1', title: '巡检远程机器', state: 'running', origin: 'api', plan: ['查看远程终端', '读取远程页面'],
    started_at_ms: state.at - 30_000, updated_at_ms: state.at - 1000, last_activity_ms: state.at - 1000, paused: false, ai_detached: false, current_step: 1,
    sessions: [
      { session_id: 'remote-term-1', kind: 'terminal', tool: 'terminal.write', state: 'running', started_at_ms: state.at - 8000 },
      { session_id: 'remote-browser-1', kind: 'browser', tool: 'browser.open', state: 'waiting_approval', started_at_ms: state.at - 4000 }
    ],
    calls: [
      { trace: 'tr-r1', task_id: 'task-remote-1', tool: 'terminal.write', plan_step: 0, title: '查看远程终端', args_summary: 'git status', state: 'done', started_at_ms: state.at - 7000, ended_at_ms: state.at - 6800, ms: 200, session_id: 'remote-term-1' },
      { trace: 'tr-r2', task_id: 'task-remote-1', tool: 'terminal.write', plan_step: 0, title: '查看远程终端', args_summary: 'npm test', state: 'running', started_at_ms: state.at - 1500, session_id: 'remote-term-1' },
      { trace: 'tr-r3', task_id: 'task-remote-1', tool: 'browser.navigate', plan_step: 1, title: '读取远程页面', args_summary: 'localhost:3000/dashboard', state: 'waiting_approval', started_at_ms: state.at - 800, session_id: 'remote-browser-1', approval_id: 'apr-remote-1' }
    ],
    client: { name: 'remote-agent', version: '2.0' }
  };
}

function remoteReadyBody(state) {
  return {
    source: 'group', device_id: OTHER_ID, task_id: 'task-remote-1', state: 'running', paused: false,
    sessions: [
      { session_id: 'remote-term-1', kind: 'terminal', tool: 'terminal.write', call: 'tr-r2', client: { name: 'remote-agent', version: '2.0' }, state: 'running' },
      { session_id: 'remote-browser-1', kind: 'browser', tool: 'browser.navigate', call: 'tr-r3', client: { name: 'remote-agent', version: '2.0' }, state: 'waiting_approval' }
    ],
    pending_approvals: 1,
    fps: 2, max_frame_bytes: 524288
  };
}

function readyBody(state, taskId) {
  const task = taskId === 'task-auto' ? autoTaskOf(state) : demoTaskOf(state);
  return {
    source: 'local', device_id: DEVICE_ID, task_id: task.task_id, state: task.state, paused: task.paused,
    sessions: task.sessions.map((s) => ({ session_id: s.session_id, kind: s.kind, tool: s.tool, call: null, client: 'claude-code', state: s.state })),
    pending_approvals: taskId === 'task-demo' && state.demo.approval.state === 'pending' ? 1 : 0, fps: 2, max_frame_bytes: 524288
  };
}
function demoTaskOf(state) {
  return {
    task_id: 'task-demo', title: state.demo.title ?? '修复 checkout 布局', state: state.taskState['task-demo'], origin: 'api',
    plan: state.demo.plan !== undefined ? state.demo.plan : PLAN,
    started_at_ms: state.at - 41_000, updated_at_ms: Date.now(), paused: state.paused['task-demo'], ai_detached: false, current_step: 2,
    sessions: state.demo.sessions ?? [
      { session_id: 'sess-browser-1', kind: 'browser', tool: 'browser.open', state: 'running', started_at_ms: state.at - 9000 },
      { session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', state: state.demo.approval.state === 'pending' ? 'waiting_approval' : 'running', started_at_ms: state.at - 5000 }
    ],
    calls: state.demo.calls,
    client: { name: 'claude-code', version: '1.0' }
  };
}
function autoTaskOf(state) {
  return {
    task_id: 'task-auto', title: '自动巡检测试', state: state.taskState['task-auto'], origin: 'auto', plan: null,
    started_at_ms: state.at - 90_000, updated_at_ms: state.at - 30_000, paused: state.paused['task-auto'], ai_detached: false, current_step: null,
    sessions: [{ session_id: 'sess-auto-term', kind: 'terminal', tool: 'terminal.write', state: 'running', started_at_ms: state.at - 3500 }],
    calls: state.auto.calls,
    client: { name: 'summrise-auto', version: '1.0' }
  };
}
function emit(state, type, payload) {
  state.seq += 1;
  const frame = { device_event: { device: DEVICE_ID, event: { v: 1, plane: 'task', seq: state.seq, ts: new Date().toISOString(), type, payload } } };
  for (const res of state.sse) res.write(`event: device\ndata: ${JSON.stringify(frame)}\n\n`);
}
function observeSend(state, event, data) {
  for (const res of state.observe) res.write(`event: observe.${event}\ndata: ${JSON.stringify(data)}\n\n`);
}
function groupStatus(role = 'admin') {
  const t = Date.now();
  const adminIds = role === 'admin' ? [DEVICE_ID, OTHER_ID] : [OTHER_ID];
  return {
    joined: true, removed: false, group: { id: GROUP_ID, name: GROUP_NAME }, role, this_device_id: DEVICE_ID,
    fence_id: 'f'.repeat(64), generation: 4, admins: adminIds, token_epoch: 7,
    policy: { member_page_destructive: false, invite_ttl_s: 600, page_grant_ttl_s: 300, max_members: 16, max_invites: 16, max_tokens: 64 },
    members: [
      { id: DEVICE_ID, name: HOSTNAME, role, is_self: true },
      { id: OTHER_ID, name: 'DESKTOP-84T3LIN', role: 'admin', is_self: false },
      { id: THIRD_ID, name: THIRD_NAME, role: 'member', is_self: false }
    ],
    sync: { state: 'fresh', last_merged_fence: 'f'.repeat(64), last_synced_ms: t - 12000, reachable_peers: 1, total_peers: 2, pending_proposals: 1, pending_ops: 0, admin_conflict: null },
    invite_reissue_required: false, invites: { live: 1, cap: 16, cleared_at_ms: null, cleared_by_fence_id: null, cleared_reason: null },
    anchor: { configured: true, pubkey: 'a'.repeat(64), fingerprint: 'sha256:9c1d4f2a7b3e' },
    recovery: { needed: false, reason: null, pending: null, last_recovery: null }, pending_acceptance: [], migration: null, legacy: null,
    mcp: { local: `${'BASE'}/mcp`, group: `${'BASE'}/mcp/all` }, version: RELEASE, updated_at_ms: t
  };
}
function baseGroupStatus(base, role = 'admin') {
  return JSON.stringify(groupStatus(role)).replaceAll('BASE', base);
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
  const now = Date.now();
  const selfRole = state.role;
  return {
    machines: [
      { id: DEVICE_ID, name: HOSTNAME, presence: 'online', version: RELEASE, role: selfRole, is_self: true, last_seen_ms: now - 1000 },
      { id: OTHER_ID, name: 'DESKTOP-84T3LIN', presence: 'online', version: RELEASE, role: 'admin', is_self: false, last_seen_ms: now - 2000 },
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
  const now = Date.now();
  const trace = (id) => `tr-${id}`;
  const base = {
    v: 1, scope: 'group', kind: 'call', group_id: GROUP_ID, door: 'group',
    credential_kind: 'fleet_token', credential_id: 'tok1', token_id: 'tok1',
    caller: 'claude-code', session_id: null, txn_id: null, epoch: 7, duration_ms: 120,
    sentence: ''
  };
  const rows = [
    { ...base, ts_ms: now - 4 * 60_000, trace: trace('g1'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'terminal.write', trace_id: 'tr-g1', outcome: 'ok', status: 200, duration_ms: 420, session_id: 'sess-remote-1', sentence: 'An AI client called terminal.write on DESKTOP-84T3LIN.' },
    { ...base, ts_ms: now - 5 * 60_000, trace: trace('g2'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'files.list', outcome: 'ok', status: 200, duration_ms: 180, sentence: 'An AI client listed files on DESKTOP-84T3LIN.' },
    { ...base, ts_ms: now - 3 * 3_600_000, trace: trace('g3'), caller_device_id: OTHER_ID, target_device_id: DEVICE_ID, device_id: DEVICE_ID, tool: 'runs.exec', outcome: 'refused', status: 403, refusal_kind: 'approval_denied', duration_ms: 15, sentence: 'A group token call to runs.exec was refused: approval denied.' },
    { ...base, ts_ms: now - 3 * 3_600_000 + 60_000, trace: trace('g4'), caller_device_id: OTHER_ID, target_device_id: DEVICE_ID, device_id: DEVICE_ID, tool: 'files.read', outcome: 'ok', status: 200, duration_ms: 64, sentence: 'A group token read files.read on DESKTOP-9VH92BJ.' },
    { ...base, ts_ms: now - 26 * 3_600_000, trace: trace('g5'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'browser.open', outcome: 'ok', status: 200, duration_ms: 2100, sentence: 'An AI client opened a browser session on DESKTOP-84T3LIN.' },
    { ...base, ts_ms: now - 26 * 3_600_000 - 60_000, trace: trace('g6'), caller_device_id: DEVICE_ID, target_device_id: OTHER_ID, device_id: OTHER_ID, tool: 'terminal.write', outcome: 'error', status: 502, duration_ms: 30_000, sentence: 'A terminal.write call to DESKTOP-84T3LIN failed with a transport error.' }
  ];
  return {
    lines: rows,
    window: { limit: 200, returned: rows.length },
    partial: true,
    observed_ms: now,
    members: [
      { id: DEVICE_ID, name: HOSTNAME, reachable: true, rows: 2, observed_ms: now - 200, error: null },
      { id: OTHER_ID, name: 'DESKTOP-84T3LIN', reachable: true, rows: 4, observed_ms: now - 300, error: null },
      { id: THIRD_ID, name: THIRD_NAME, reachable: false, rows: 0, observed_ms: now - 400, error: 'unreachable' }
    ],
    unreachable: [{ id: THIRD_ID, name: THIRD_NAME, error: 'unreachable' }],
    note: null
  };
}

function groupProposalsDoc(state) {
  const now = Date.now();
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
  const now = Date.now();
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
  const entry = { at: Date.now(), method, path: pathname, search: url.search, origin: req.headers.origin ?? null, status: null };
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
    return reply(200, JSON.parse(baseGroupStatus(base, state.role)));
  }
  if (method === 'GET' && pathname === '/api/panel') return reply(200, panelDoc(state, base));
  if (method === 'POST' && pathname === '/api/panel/update') {
    state.updateRequests += 1;
    state.panelCheckAt = Date.now();
    state.panelCheckTrigger = 'schedule';
    return reply(303, '', { location: '/' });
  }
  if (method === 'GET' && pathname === '/api/group/fleet') return reply(200, groupFleetDoc(state));
  if (pathname === '/api/local/tasks' && method === 'GET') {
    return reply(200, { tasks: state.joined ? [demoTaskOf(state), autoTaskOf(state)] : [] });
  }
  if (method === 'GET' && pathname === '/api/local/tasks/task-demo') return state.joined ? reply(200, { task: demoTaskOf(state), calls: state.demo.calls }) : reply(404, { error: 'task_unknown' });
  if (method === 'GET' && pathname === '/api/local/tasks/task-auto') return state.joined ? reply(200, { task: autoTaskOf(state), calls: state.auto.calls }) : reply(404, { error: 'task_unknown' });
  if (method === 'GET' && pathname === '/api/local/operator') {
    return reply(200, { v: 1, revision: 5, operator_paused: state.operatorPaused, paused_tasks: Object.entries(state.paused).filter(([, p]) => p).map(([id]) => id), pending_approvals: state.joined && state.demo.approval.state === 'pending' ? 1 : 0, observe_connections: state.observeOpen, tasks: state.joined ? [{ task_id: 'task-demo', state: state.taskState['task-demo'], paused: state.paused['task-demo'] }, { task_id: 'task-auto', state: state.taskState['task-auto'], paused: state.paused['task-auto'] }] : [], observe: { connections: state.observeOpen, task_id: 'task-demo', sessions: [] } });
  }
  if (method === 'GET' && pathname === '/api/local/approvals') {
    const a = state.demo.approval;
    return reply(200, { pending: state.joined && a.state === 'pending' ? [a] : [], recent: state.joined ? state.demo.recent : [], limits: { max_pending: 32, max_pending_per_holder: 4, max_pending_per_task: 4, ttl_max_ms: 3600000 }, revision: 7 });
  }
  if (method === 'GET' && pathname === '/api/local/approvals/policy') return reply(200, policyDoc(state));
  if (method === 'POST' && pathname === '/api/local/approvals/policy') {
    const body = state.lastBody ?? {};
    const expected = typeof body.expected_revision === 'number' ? body.expected_revision : null;
    if (state.policyConflictOnce === true) {
      state.policyConflictOnce = false;
      state.policy.revision = 3;
      state.policy.updated_at_ms = Date.now();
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
    state.policy.updated_at_ms = Date.now();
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
    const now = Date.now();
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
    emit(state, paused ? (scope === 'all' ? 'operator.paused' : 'task.paused') : (scope === 'all' ? 'operator.resumed' : 'task.resumed'), scope === 'all' ? { scope: 'all', paused, paused_at_ms: Date.now() } : { task_id: 'task-demo', paused, paused_at_ms: Date.now() });
    return reply(200, { revision: 6, operator_paused: scope === 'all' ? paused : false, task_id: taskId, paused, changed: true });
  }
  if (method === 'POST' && /^\/api\/local\/operator\/tasks\/[^/]+\/takeover$/.test(pathname)) {
    const running = state.demo.calls.find((c) => c.trace === 'tr-3' && c.state === 'running');
    if (state.takeover409 && running !== undefined) {
      state.takeover409 = false;
      return reply(409, { error: 'calls_in_flight', message: 'calls in flight', calls: [{ trace: 'tr-3', tool: 'browser.eval', session_id: 'sess-browser-1', elapsed_ms: 3200 }] });
    }
    const now = Date.now();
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
    const now = Date.now();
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
    call.state = 'cancelled'; call.ended_at_ms = Date.now();
    state.cancelled.add(trace);
    emit(state, 'call.finished', { trace, task_id: 'task-demo', tool: call.tool, state: 'cancelled', ended_at_ms: Date.now() });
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
      const now = Date.now();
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
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-store', 'x-accel-buffering': 'no' });
    res.write(': open\n\n');
    res.write(`event: snapshot\ndata: ${JSON.stringify({ lines: [], running: [] })}\n\n`);
    state.sse.add(res);
    const cleanup = () => state.sse.delete(res);
    req.on('close', cleanup); res.on('close', cleanup);
    return undefined;
  }
  if (method === 'GET' && pathname === '/api/local/observe') {
    const taskId = url.searchParams.get('task') ?? '';
    if (taskId !== 'task-demo' && taskId !== 'task-auto') return reply(404, { error: 'task_unknown' });
    res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8', 'cache-control': 'no-store', 'x-accel-buffering': 'no' });
    res.write(': open\n\n');
    state.observe.add(res);
    state.observeConnections += 1;
    state.observeOpen = state.observe.size;
    res.write(`event: observe.ready\ndata: ${JSON.stringify(readyBody(state, taskId))}\n\n`);
    if (taskId === 'task-demo') {
      const now = Date.now();
      if (state.layout === true) {
        // Layout leg: the task owns a Terminal session and one Run execution. The Run tail comes
        // only from this task's observation stream; Files/Runs history come from the local tool
        // sheet through the MCP door below, never from the task stage.
        res.write(`event: observe.frame\ndata: ${JSON.stringify({ task_id: 'task-demo', session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', call: 'tr-l3', state: 'running', seq: ++state.seq, at_ms: now, frame: { format: 'text', text: LAYOUT_TERM_TEXT, lines: LAYOUT_TERM_TEXT.split('\n').length, bytes: LAYOUT_TERM_TEXT.length } })}\n\n`);
        res.write(`event: observe.frame\ndata: ${JSON.stringify({ task_id: 'task-demo', session_id: 'run:run-layout-1', kind: 'run', tool: 'runs.exec', state: 'succeeded', seq: ++state.seq, at_ms: now, frame: { format: 'run', run_id: 'run-layout-1', run_state: 'succeeded', tail: LAYOUT_RUN_TAIL, lines: LAYOUT_RUN_TAIL.split('\n').length, bytes: LAYOUT_RUN_TAIL.length, truncated: false } })}\n\n`);
      } else if (state.layout === 'local-only') {
        // Local-only task: no observable session frames at all; the stage must stay honest and
        // empty while the sidebar carries the Files/Runs calls.
      } else {
        res.write(`event: observe.frame\ndata: ${JSON.stringify({ task_id: 'task-demo', session_id: 'sess-browser-1', kind: 'browser', tool: 'browser.open', call: 'tr-1', state: 'running', seq: ++state.seq, at_ms: now, frame: { format: 'image', mime: 'image/png', data: PAGE_B64, bytes: PAGE_IMAGE.length, width: 742, height: 488 } })}\n\n`);
        res.write(`event: observe.frame\ndata: ${JSON.stringify({ task_id: 'task-demo', session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', call: 'tr-4', state: 'waiting_approval', seq: ++state.seq, at_ms: now, frame: { format: 'text', text: TERM_TEXT, lines: 9, bytes: TERM_TEXT.length } })}\n\n`);
      }
    } else {
      res.write(`event: observe.frame\ndata: ${JSON.stringify({ task_id: 'task-auto', session_id: 'sess-auto-term', kind: 'terminal', tool: 'terminal.write', call: 'tr-a2', state: 'running', seq: ++state.seq, at_ms: Date.now(), frame: { format: 'text', text: AUTO_TEXT, lines: 4, bytes: AUTO_TEXT.length } })}\n\n`);
    }
    const cleanup = () => { state.observe.delete(res); state.observeOpen = state.observe.size; };
    req.on('close', cleanup); res.on('close', cleanup);
    return undefined;
  }
  if (method === 'POST' && pathname === '/api/local/mcp') {
    state.mcpBodies.push(state.lastBody ?? {});
    const body = state.lastBody ?? {};
    if (body.method === 'initialize') return reply(200, { jsonrpc: '2.0', id: body.id ?? null, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'summrise-device', version: RELEASE } } });
    if (body.method === 'tools/list') {
      // The layout leg opens 本机 · 工具 and needs a representative catalogue; the other legs keep
      // the empty answer so their request counts and refusal paths stay unchanged.
      const tools = state.layout === true || state.enTools === true ? [
        { name: 'files.list', description: 'List files in a workspace root', annotations: { readOnlyHint: true } },
        { name: 'files.read', description: 'Read a text file', annotations: { readOnlyHint: true } },
        { name: 'terminal.write', description: 'Write input into a terminal session', annotations: { destructiveHint: true } },
        { name: 'runs.exec', description: 'Run a command and observe it', annotations: { destructiveHint: true } },
        { name: 'host.facts', description: 'Read host facts', annotations: { readOnlyHint: true } },
        { name: 'host.restart', description: 'Restart the Summrise app', annotations: { destructiveHint: true } },
        { name: 'plugins.list', description: 'List installed plugins', annotations: { readOnlyHint: true } },
        { name: 'memory.search', description: 'Search long-term memory', annotations: { readOnlyHint: true } },
        { name: 'system.process_list', description: 'List background processes', annotations: { readOnlyHint: true } },
        { name: 'system.process_kill', description: 'End a background process', annotations: { destructiveHint: true } }
      ] : [];
      return reply(200, { jsonrpc: '2.0', id: body.id ?? null, result: { tools } });
    }
    if ((state.layout === true || state.layout === 'local-only' || state.enTools === true) && body.method === 'tools/call') {
      // Only the layout leg opens the local Files/Runs tools and reads the task Run's record; the
      // other legs keep the empty generic answer so their request counts and refusal paths stay
      // unchanged.
      const name = body.params?.name;
      const args = body.params?.arguments ?? {};
      const text = (value) => reply(200, {
        jsonrpc: '2.0', id: body.id ?? null,
        result: { content: [{ type: 'text', text: typeof value === 'string' ? value : JSON.stringify(value) }] }
      });
      const run = { id: 'run-layout-1', command: 'npm', args: ['run', 'build'], cwd: '/home/operator/project', exit_code: 0, timed_out: false, duration_ms: 42, started_at_ms: state.at - 6000, stdout_bytes: LAYOUT_RUN_TAIL.length, stderr_bytes: 0 };
      if (name === 'txn.begin') return text({ txn: 'txn-layout-1' });
      if (name === 'files.list') return text(args.root === 'shared' ? [] : [
        { name: 'notes.txt', kind: 'file', len: 12 },
        { name: 'docs', kind: 'directory', len: 0 }
      ]);
      if (name === 'runs.list') return text([run]);
      if (name === 'runs.get') return text(run);
      // 本机 · 工具 / 机器 reads: a small, honest machine with one plugin, two memories, facts and processes.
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
      // Memory: the shipped 2.2.8 store answers the bare `[{id,text,tags}]` array and confirms
      // append/update/delete with the device's own JSON (`{appended}`, `{id,text,tags}`, `{deleted}`).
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
        machine: 'DESKTOP-9VH92BJ',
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
  if (pathname === '/api/group/tokens' && method === 'GET') return reply(200, { tokens: state.tokens, token_epoch: 7, synced_ms: Date.now() - 1000, pending_ops: 0 });
  if (pathname === '/api/group/tokens' && method === 'POST') {
    const body = state.lastBody ?? {};
    const name = typeof body.name === 'string' ? body.name.trim() : '';
    const deviceIds = Array.isArray(body.device_ids) ? body.device_ids.filter((id) => typeof id === 'string') : [];
    if (name === '') return reply(400, { error: 'invalid_request', message: 'a token name is required' });
    if (deviceIds.length === 0) return reply(400, { error: 'invalid_request', message: 'choose at least one machine' });
    state.tokenSeq += 1;
    const id = `tok${state.tokenSeq}`;
    const record = { id, name, kind: 'fleet', device_ids: deviceIds, allow_destructive: body.allow_destructive === true, created_ms: Date.now(), expires_ms: typeof body.expires_in_s === 'number' ? Date.now() + body.expires_in_s * 1000 : null, revoked: false };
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

async function newPage(browser, base, { viewport = { width: 1600, height: 896 }, onboarded = true, locale = 'zh' } = {}) {
  const context = await browser.newContext({ viewport, deviceScaleFactor: 1, permissions: ['clipboard-read', 'clipboard-write'] });
  await context.addInitScript(({ onboarded, locale }) => {
    try {
      if (onboarded) localStorage.setItem('summrise.local.onboarded', '1');
      if (locale) localStorage.setItem('summrise.locale', locale);
      window.__requests = [];
      window.__errors = [];
      window.addEventListener('error', (e) => window.__errors.push(String(e.message)));
    } catch { /* storage */ }
  }, { onboarded, locale });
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
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: false });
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
    await waitFor(() => page.locator('[data-lf-desktop-idle="true"]').isVisible(), { label: 'honest idle desktop' });
    const idleText = await page.locator('[data-lf-desktop-idle="true"]').innerText();
    assert(idleText.includes('等待 AI 操作'), 'idle desktop heading');
    assert((await page.locator('[data-lf-window]').count()) === 0, 'no fabricated AI windows before a task exists');
    assert((await page.locator('[data-lf-window-tab]').count()) === 0, 'no window tabs before a task exists');
    assert(!emptyText.includes('Sessions on this machine') && !emptyText.includes('New session'), 'no embedded session manager in the idle stage');
    assert((await page.locator('[data-lf-dock-btn="terminal"]').count()) === 1, 'local tools are explicit Dock entries, not pre-opened sessions');
    await waitFor(() => page.locator('[data-lf-ops-empty] .linkbtn').isVisible(), { label: 'access button' });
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

async function runAiLeg(browser, html, evidenceDir, shotsOnly = false) {
  const state = createState({ joined: true });
  const approvalTtl = Number(process.env.GATE_APPROVAL_TTL_MS || 60_000);
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, viewport: { width: 1600, height: 896 } });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-approval]').isVisible(), { label: 'pending approval card' });
    await waitFor(async () => page.evaluate(() => { const img = document.querySelector('.obs-frame'); return img instanceof HTMLImageElement && img.complete && img.naturalWidth > 0; }), { label: 'browser observation image' });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(150);

    // 1) Redesigned desktop geometry, fonts, palette, text.
    const geo = await geometry(page);
    if (process.env.GATE_DEBUG_GEO) console.log('GEO_DEBUG', JSON.stringify(geo));
    const expected = {
      topbar: [1, 1, 1598, 52], rail: [1, 53, 68, 842], ops: [69, 53, 320, 842],
      browser: [434, 134, 744, 566], terminal: [1186, 180, 368, 336], stage: [405, 109, 1178, 770],
      dock: [910, 804, 168, 58]
    };
    for (const [key, want] of Object.entries(expected)) {
      const got = geo[key];
      assert(got !== null, `geometry ${key} present`);
      for (let i = 0; i < 4; i += 1) assert(Math.abs(got[i] - want[i]) <= 2, `geometry ${key}[${i}]: expected ~${want[i]}, got ${got[i]} (${JSON.stringify(got)})`);
    }
    const fnt = await fonts(page);
    assert(fnt.loadedInter, `Inter bundled/loaded: ${JSON.stringify(fnt.inter)}`);
    assert(fnt.loadedSc, `Noto SC bundled/loaded: ${JSON.stringify(fnt.sc)}`);
    assert(/Inter/.test(fnt.body) && /Noto SC/.test(fnt.body), `body font stack: ${fnt.body}`);
    const pal = await palette(page);
    assertEqual(pal.app, 'rgb(255, 255, 255)', 'white app ground');
    assertEqual(pal.allow, 'rgb(194, 65, 12)', 'allow button is brand orange #c2410c');
    assert(pal.terminal === 'rgb(14, 17, 23)', `terminal window is dark (#0e1117): ${pal.terminal}`);
    assert(pal.stageBgImage !== null && /gradient/.test(pal.stageBgImage), 'stage uses the silver glass gradient');
    const bodyText = await page.locator('body').innerText();
    if (process.env.GATE_DEBUG_GEO) console.log('BODY_DEBUG', JSON.stringify(bodyText.slice(0, 2600)));
    for (const needle of ['AI 操作', '实时', '任务：修复 checkout 布局 · 5 步 · 1 个等待确认', '全部\n5', '浏览器\n3', '终端\n1', '文件\n0', '打开 checkout 页面', '填写卡号', '点击 “Pay” 按钮', '进行中', '运行构建', '等待确认', 'terminal.write', '本机 Terminal', 'npm run build', 'cwd ~/summrise-product', '允许一次', '拒绝', '只读构建', '验证结果页', '待执行', 'AI 计划', '3 / 5', '下一步：运行本地构建，再读取页面确认结果', '接手操作', 'AI 正在操作', '浏览器会话', '终端会话 #1', 'AI 操作中', '下一步 · 待批准', '等待确认', '允许后 AI 自动切到 Terminal 并运行', '步骤 3 / 5', 'browser.eval', '点击 Pay 按钮', 'Group: home', 'Local']) {
      assert(bodyText.includes(needle) || bodyText.replace(/\s+/g, ' ').includes(needle.replace(/\n/g, ' ')), `board-1 text ${JSON.stringify(needle)}`);
    }
    assert(/预计 \d+s · 只读构建/.test(bodyText), 'approval countdown + read-only build note');
    assert(/AI 正在操作\s*\d\d:\d\d/.test(bodyText.replace(/\n/g, ' ')), 'live elapsed chip');
    const imgBox = geo.img; assert(imgBox !== null && imgBox[2] === 742 && imgBox[3] === 488, `observation frame fills the page viewport: ${JSON.stringify(imgBox)}`);
    assertEqual(await page.evaluate(() => getComputedStyle(document.querySelector('.obs-frame')).objectFit), 'contain', 'observed page is shown whole (contain), never cover-cropped');
    assertEqual(await count(state, 'GET', '/events'), 1, 'one /events SSE');
    assertEqual(await count(state, 'GET', '/api/local/observe'), 1, 'one observation SSE');
    assertEqual(await count(state, 'GET', '/api/local/tasks'), 1, 'one tasks list read');
    assertEqual(await count(state, 'GET', '/api/local/tasks/task-demo'), 1, 'one task detail read');
    assertEqual(await count(state, 'GET', '/api/local/approvals'), 1, 'one approvals read');
    assertEqual(await count(state, 'GET', '/api/local/operator'), 1, 'one operator read');
    assert(state.cookies.length === 0, 'no cookies set');
    assert(external.length === 0, `no external requests: ${external.join(',')}`);
    // The retired board-1 mockup is a historical reference, not the target: the stage is now a
    // real desktop (draggable/closable/maximizable windows, local Dock, no fabricated sessions).
    // Pixel comparison to that old mockup is therefore opt-in only.
    if (process.env.GATE_LEGACY_REF === '1') {
      const refDom = await compareRefDom(browser, page);
      evidence.refDom = refDom === null ? null : { total: refDom.total, maxDelta: refDom.maxDelta, failures: refDom.failures };
      if (refDom !== null) {
        writeFileSync(path.join(evidenceDir, 'dom-compare-vs-ref.json'), JSON.stringify(refDom, null, 2));
      }
    } else {
      evidence.refDom = null;
    }
    evidence.geometry = geo;
    evidence.fonts = fnt;
    evidence.palette = pal;

    // 2) Evidence screenshots: board-1 1600×896, then 1200×800 and 760×900 (no horizontal scroll).
    mkdirSync(evidenceDir, { recursive: true });
    const shot1600 = path.join(evidenceDir, 'ai-1600x896.png');
    await page.screenshot({ path: shot1600 });
    const comparePath = await composeCompare(browser, shot1600, path.join(evidenceDir, 'board1-ref-vs-ours.png'));
    const overlayPath = await composeOverlay(browser, shot1600, path.join(evidenceDir, 'board1-overlay-50.png'));
    evidence.screenshot1600 = shot1600;
    evidence.compare = comparePath;
    evidence.overlay = overlayPath;
    await page.setViewportSize({ width: 1200, height: 800 });
    await page.waitForTimeout(250);
    const narrow1200 = await page.evaluate(() => ({ sw: document.documentElement.scrollWidth, iw: innerWidth, sh: document.documentElement.scrollHeight, ih: innerHeight }));
    assert(narrow1200.sw <= narrow1200.iw, `no horizontal scroll at 1200: ${JSON.stringify(narrow1200)}`);
    const medium = await page.evaluate(() => {
      const stage = document.querySelector('[data-lf-stage-surface]')?.getBoundingClientRect();
      const read = (kind) => {
        const el = document.querySelector(`[data-lf-window="${kind}"]`);
        if (el === null) return null;
        const r = el.getBoundingClientRect();
        return { x: r.x, y: r.y, w: r.width, h: r.height, z: Number(getComputedStyle(el).zIndex) || 0, tile: el.getAttribute('data-lf-win-tile') };
      };
      return { stage: stage ? { x: stage.x, y: stage.y, w: stage.width, h: stage.height } : null, browser: read('browser'), terminal: read('terminal') };
    });
    assert(medium.stage !== null && medium.browser !== null && medium.terminal !== null, `medium windows present: ${JSON.stringify(medium)}`);
    assert(medium.browser.tile !== null && medium.terminal.tile !== null, `medium pair uses the stacked tile: ${JSON.stringify(medium)}`);
    assert(medium.browser.w >= 600 && Math.abs(medium.browser.w - medium.terminal.w) <= 2, `medium Browser and Terminal share the full row: ${JSON.stringify(medium)}`);
    assert(medium.browser.y + medium.browser.h + 10 <= medium.terminal.y, `medium Browser sits above Terminal without overlap: ${JSON.stringify(medium)}`);
    assert(medium.terminal.y + medium.terminal.h <= medium.stage.y + medium.stage.h - 60, `medium Terminal stays above the Dock margin: ${JSON.stringify(medium)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'ai-1200x800.png') });
    await page.setViewportSize({ width: 760, height: 900 });
    await page.waitForTimeout(250);
    const narrow760 = await page.evaluate(() => ({ sw: document.documentElement.scrollWidth, iw: innerWidth, sh: document.documentElement.scrollHeight, ih: innerHeight }));
    assert(narrow760.sw <= narrow760.iw, `no horizontal scroll at 760: ${JSON.stringify(narrow760)}`);
    const narrowDeck = await page.evaluate(() => {
      const read = (kind) => {
        const el = document.querySelector(`[data-lf-window="${kind}"]`);
        if (el === null) return null;
        const r = el.getBoundingClientRect();
        return { x: r.x, y: r.y, w: r.width, h: r.height, z: Number(getComputedStyle(el).zIndex) || 0 };
      };
      return { browser: read('browser'), terminal: read('terminal'), dock: document.querySelector('[data-lf-dock]')?.getBoundingClientRect() };
    });
    assert(narrowDeck.browser !== null && narrowDeck.terminal !== null, `narrow pair present: ${JSON.stringify(narrowDeck)}`);
    assert(narrowDeck.browser.w >= 600 && narrowDeck.terminal.h >= 160, `narrow Browser fills the row and Terminal keeps a readable deck: ${JSON.stringify(narrowDeck)}`);
    assert(narrowDeck.terminal.z > narrowDeck.browser.z, `narrow Terminal is an above-Browser deck, not hidden behind it: ${JSON.stringify(narrowDeck)}`);
    assert(narrowDeck.dock !== null && narrowDeck.terminal.y + narrowDeck.terminal.h <= narrowDeck.dock.y + 1, `narrow Terminal deck rests above the Dock: ${JSON.stringify(narrowDeck)}`);
    const narrowTail = await page.locator('.win.terminal-win .tline').allInnerTexts();
    assert(narrowTail.length >= 2 && narrowTail.length <= 5, `narrow Terminal shows only the lines its deck holds: ${JSON.stringify(narrowTail)}`);
    assert(narrowTail.some((line) => line.includes('built in 4.20s')), `narrow Terminal deck shows the newest tail, not clipped early lines: ${JSON.stringify(narrowTail)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'ai-760x900.png') });
    evidence.narrow = { narrow1200, narrow760 };
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(250);
    if (shotsOnly) {
      evidence.shotsOnly = true;
      return evidence;
    }

    // 3) Idle: no polling / heartbeat / re-reads.
    const idleBefore = state.requests.length;
    await page.waitForTimeout(1300);
    const idleNew = state.requests.slice(idleBefore).map((r) => `${r.method} ${r.path}`);
    // With the short evidence TTL the pending approval expires while the page sits idle; the one
    // bounded expiry reconcile read is expected, nothing else. The default 60s run must be silent.
    const shortTtl = Number(process.env.GATE_APPROVAL_TTL_MS || 60_000) < 30_000;
    if (shortTtl) {
      assert(idleNew.length <= 1 && idleNew.every((r) => r === 'GET /api/local/approvals'), `idle during short TTL: ${JSON.stringify(idleNew)}`);
    } else {
      assertEqual(idleNew.length, 0, `no requests while idle (no polling): ${JSON.stringify(idleNew)}`);
    }

    // 4) Approval allow: optimistic removal + history row + NO re-read.
    await page.locator('[data-lf-approval-allow]').click();
    await waitFor(async () => (await page.locator('[data-lf-approval="apr_1"]').count()) === 0, { label: 'approval leaves after 200' });
    await waitFor(() => page.locator('[data-lf-approval-history] [data-lf-history-approval="apr_1"]').isVisible(), { label: 'history row' });
    const afterAllow = { approvalsGets: await count(state, 'GET', '/api/local/approvals'), detailGets: await count(state, 'GET', '/api/local/tasks/task-demo'), listGets: await count(state, 'GET', '/api/local/tasks'), decisionPosts: state.requests.filter((r) => r.method === 'POST' && r.path === '/api/local/approvals/apr_1/decision').length };
    assertEqual(afterAllow.decisionPosts, 1, 'one approval decision POST');
    assertEqual(afterAllow.approvalsGets, 1, 'no approvals re-read after a successful decision');
    assertEqual(afterAllow.detailGets, 1, 'no task re-read after a successful decision');
    assertEqual(afterAllow.listGets, 1, 'no list re-read after a successful decision');
    const hist = await page.locator('[data-lf-approval-history]').innerText();
    assert(hist.includes('处理记录') && hist.includes('已允许') && hist.includes('terminal.write'), `history row content: ${hist}`);
    assert((await page.locator('[data-lf-window="terminal"]').innerText()).includes('✓ build finished'), 'terminal observation receives the pushed post-approval frame');

    // 5) Pause / resume (topbar) — optimistic, one POST each, no reads.
    await page.locator('[data-lf-pause]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('AI 已暂停'), { label: 'paused chip' });
    assertEqual(state.lastBody?.paused === true && state.operatorPaused, true, 'pause POST scope all');
    await page.locator('[data-lf-pause]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('AI 正在操作'), { label: 'resumed chip' });
    assertEqual(state.operatorPaused, false, 'resume POST');
    assertEqual(await count(state, 'GET', '/api/local/operator'), 1, 'no operator re-read after pause/resume');

    // 6) Filters (counts + steps).
    await page.locator('[data-lf-ops-filter="terminal"]').click();
    await waitFor(async () => (await page.locator('[data-lf-step-wrap]').count()) === 1, { label: 'terminal filter' });
    assert((await page.locator('[data-lf-ops]').innerText()).includes('运行构建'), 'terminal filter keeps the terminal step');
    await page.locator('[data-lf-ops-filter="all"]').click();
    await waitFor(async () => (await page.locator('[data-lf-step-wrap]').count()) === 5, { label: 'all filter' });

    // 7) Follow + window focus + Mission Control keyboard.
    assertEqual(await page.locator('[data-lf-follow]').getAttribute('aria-checked'), 'true', 'follow on by default');
    await page.locator('[data-lf-window-tab="terminal"]').click();
    await page.waitForFunction(() => document.querySelector('[data-lf-dock]')?.getAttribute('data-lf-dock-active') === 'terminal', null, { timeout: 6000 });
    assertEqual(await page.locator('[data-lf-follow]').getAttribute('aria-checked'), 'false', 'clicking a window locks follow');
    await page.locator('[data-lf-follow]').click();
    // Follow picks the newest running call: the approved terminal write (tr-4) started after tr-3.
    await page.waitForFunction(() => document.querySelector('[data-lf-dock]')?.getAttribute('data-lf-dock-active') === 'terminal', null, { timeout: 6000 });

    // 7a) The operation display is a real desktop: drag/clamp, focus/z-order, close/reopen from
    // the Dock, minimize/restore and maximize/restore all work with the mouse.
    const boxOf = async (selector) => {
      const box = await page.locator(selector).boundingBox();
      assert(box !== null, `bounding box for ${selector}`);
      return box;
    };
    const browserSel = '[data-lf-window="browser"]';
    const terminalSel = '[data-lf-window="terminal"]';
    const stageBox = await boxOf('[data-lf-stage-surface]');
    const browserBefore = await boxOf(browserSel);
    const dragBar = await boxOf(`${browserSel} [data-lf-win-drag="true"]`);
    await page.mouse.move(dragBar.x + dragBar.width / 2, dragBar.y + dragBar.height / 2);
    await page.mouse.down();
    await page.mouse.move(dragBar.x + dragBar.width / 2 + 54, dragBar.y + dragBar.height / 2 + 32, { steps: 6 });
    await page.mouse.up();
    await page.waitForTimeout(120);
    const browserMoved = await boxOf(browserSel);
    assert(Math.abs(browserMoved.x - browserBefore.x - 54) <= 3 && Math.abs(browserMoved.y - browserBefore.y - 32) <= 3, `browser window drags: ${JSON.stringify({ browserBefore, browserMoved })}`);
    assertEqual(await page.locator(browserSel).getAttribute('data-lf-win-offset'), '54,32', 'drag offset persisted on the window');
    // Drag far past the bottom-right: the window is clamped inside the stage.
    const clampBar = await boxOf(`${browserSel} [data-lf-win-drag="true"]`);
    await page.mouse.move(clampBar.x + 60, clampBar.y + 10);
    await page.mouse.down();
    await page.mouse.move(stageBox.x + stageBox.width + 120, stageBox.y + stageBox.height + 120, { steps: 8 });
    await page.mouse.up();
    await page.waitForTimeout(120);
    const browserClamped = await boxOf(browserSel);
    assert(browserClamped.x >= stageBox.x - 1 && browserClamped.y >= stageBox.y - 1 && browserClamped.x + browserClamped.width <= stageBox.x + stageBox.width + 2 && browserClamped.y + browserClamped.height <= stageBox.y + stageBox.height + 2, `window clamps inside stage: ${JSON.stringify({ stageBox, browserClamped })}`);
    // Focus and z-order: clicking the terminal title bar makes it the active top window.
    await page.locator(`${terminalSel} [data-lf-win-drag="true"]`).click({ position: { x: 70, y: 12 } });
    await page.waitForFunction(() => document.querySelector('[data-lf-window="terminal"]')?.getAttribute('data-lf-win-active') === 'true', null, { timeout: 4000 });
    const zOrder = await page.evaluate(() => ['browser', 'terminal'].map((kind) => Number(getComputedStyle(document.querySelector(`[data-lf-window="${kind}"]`)).zIndex) || 0));
    assert(zOrder[1] > zOrder[0], `focused terminal is above browser: ${JSON.stringify(zOrder)}`);
    // Close terminal → it disappears, Dock reports closed, clicking Dock reopens and focuses it.
    await page.locator(`${terminalSel} [data-lf-win-close="true"]`).click();
    await page.waitForFunction(() => !document.querySelector('[data-lf-window="terminal"]'), null, { timeout: 4000 });
    assertEqual(await page.locator('[data-lf-dock-btn="terminal"]').getAttribute('aria-pressed'), 'false', 'closed terminal leaves the Dock unselected');
    await page.locator('[data-lf-dock-btn="terminal"]').click();
    await page.waitForFunction(() => document.querySelector('[data-lf-window="terminal"]')?.getAttribute('data-lf-win-active') === 'true', null, { timeout: 4000 });
    // Minimize browser → hidden, Dock restores it.
    await page.locator(`${browserSel} [data-lf-win-min="true"]`).click();
    await page.waitForFunction(() => !document.querySelector('[data-lf-window="browser"]'), null, { timeout: 4000 });
    await page.locator('[data-lf-dock-btn="browser"]').click();
    await page.waitForFunction(() => document.querySelector('[data-lf-window="browser"]')?.getAttribute('data-lf-win-active') === 'true', null, { timeout: 4000 });
    // Maximize fills the stage; restoring returns to the previous size.
    const browserNormal = await boxOf(browserSel);
    await page.locator(`${browserSel} [data-lf-win-max="true"]`).click();
    await page.waitForFunction(() => document.querySelector('[data-lf-window="browser"]')?.getAttribute('data-lf-win-maximized') === 'true', null, { timeout: 4000 });
    await page.waitForTimeout(150);
    const browserMax = await boxOf(browserSel);
    assert(Math.abs(browserMax.x - stageBox.x) <= 2 && Math.abs(browserMax.y - stageBox.y) <= 2 && Math.abs(browserMax.width - stageBox.width) <= 2 && Math.abs(browserMax.height - stageBox.height) <= 2, `maximized window fills the stage: ${JSON.stringify({ stageBox, browserMax })}`);
    await page.screenshot({ path: path.join(evidenceDir, 'desktop-maximized-1600x896.png') });
    await page.locator(`${browserSel} [data-lf-win-max="true"]`).click();
    await page.waitForFunction(() => document.querySelector('[data-lf-window="browser"]')?.getAttribute('data-lf-win-maximized') === 'false', null, { timeout: 4000 });
    const browserRestored = await boxOf(browserSel);
    assert(Math.abs(browserRestored.width - browserNormal.width) <= 2 && Math.abs(browserRestored.height - browserNormal.height) <= 2, `restored size matches: ${JSON.stringify({ browserNormal, browserRestored })}`);
    evidence.desktop = { browserBefore, browserMoved, browserClamped, browserMax, browserRestored, zOrder };
    // Put the workstation back on the terminal/follow state the remaining steps expect.
    await page.locator('[data-lf-window-tab="terminal"]').click();
    await page.locator('[data-lf-follow]').click();
    await page.waitForFunction(() => document.querySelector('[data-lf-dock]')?.getAttribute('data-lf-dock-active') === 'terminal', null, { timeout: 4000 });

    await page.keyboard.press('Alt+m');
    await waitFor(() => page.locator('[data-lf-mission="true"]').isVisible(), { label: 'mission control opens (Alt+M)' });
    const mcText = await page.locator('[data-lf-mission="true"]').innerText();
    for (const needle of ['窗口总览', '浏览器会话', '终端会话 #1', '窗口来自真实操作']) assert(mcText.includes(needle), `mission control text ${needle}`);
    assertEqual(await page.locator('[data-lf-mission-card]').count(), 2, 'mission control shows only the two real AI windows');
    assert(!mcText.includes('Files'), 'mission control has no fabricated Files card');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'board2-mission-control-1600x896.png') });
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-mission="true"]').count()) === 0, { label: 'mission control closes (Esc)' });

    // 8) Takeover: 409 in-flight prompt → cancel the call and take over → handed over.
    await page.locator('[data-lf-takeover]').click();
    await waitFor(() => page.locator('[data-lf-takeover-inflight]').isVisible(), { label: '409 in-flight prompt' });
    const inflightText = await page.locator('[data-lf-takeover-inflight]').innerText();
    assert(inflightText.includes('还有 1 个调用在进行中') || inflightText.includes('取消这些调用并接手'), `in-flight prompt: ${inflightText}`);
    assert(inflightText.includes('browser.eval'), 'in-flight call names browser.eval');
    await page.locator('[data-lf-takeover-cancel]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('你已接手'), { label: 'handed over live chip' });
    assert(state.cancelled.has('tr-3'), 'in-flight call cancelled before takeover');
    await waitFor(() => page.locator('[data-lf-handback]').isVisible(), { label: 'handback button' });
    assert((await page.locator('[data-lf-window="terminal"] [data-lf-interactive="terminal"]').count()) > 0, 'terminal becomes the interactive operator view after takeover');
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'ai-handed-over-1600x896.png') });
    assertEqual(await count(state, 'GET', '/api/local/observe'), 1, 'no new observe connection while handed over');
    assertEqual(state.observeOpen, 0, 'observation SSE closed on handover');
    assertEqual(await page.locator('[data-lf-pause]').count(), 0, 'pause hidden while handed over');

    // 9) Handback: running again, follow resumes, one new observation stream.
    await page.locator('[data-lf-handback]').click();
    await waitFor(async () => (await page.locator('[data-lf-live-chip]').innerText()).includes('AI 正在操作'), { label: 'handback resumes' });
    await waitFor(() => count(state, 'GET', '/api/local/observe') === 2, { label: 'observe reopens after handback' });
    assertEqual(await count(state, 'GET', '/api/local/tasks/task-demo'), 1, 'no read after takeover/handback success');

    // 10) End dialog: outcome + optional reason → ended note, observation closed.
    await page.locator('[data-lf-end-task]').click();
    await waitFor(() => page.locator('[data-lf-end-dialog]').isVisible(), { label: 'end dialog' });
    const dialogText = await page.locator('[data-lf-end-dialog]').innerText();
    assert(dialogText.includes('结束任务') && dialogText.includes('标记为完成') && dialogText.includes('中止') && dialogText.includes('结束后 AI 不能再调用此任务'), 'end dialog copy');
    await page.waitForTimeout(150);
    await page.screenshot({ path: path.join(evidenceDir, 'ai-end-dialog-1600x896.png') });
    await page.locator('[data-lf-end-outcome="completed"]').click();
    await page.locator('[data-lf-end-reason]').fill('构建通过，提前收尾');
    await page.locator('[data-lf-end-confirm]').click();
    await waitFor(async () => (await page.locator('[data-lf-end-dialog]').count()) === 0, { label: 'end dialog closes' });
    await waitFor(() => page.locator('[data-lf-ended-note]').isVisible(), { label: 'ended note' });
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'ai-ended-1600x896.png') });
    assertEqual(state.lastBody?.outcome, 'completed', 'end outcome body');
    assert(state.taskState['task-demo'] === 'completed', 'fixture task completed');
    assertEqual(await count(state, 'GET', '/api/local/tasks/task-demo'), 1, 'no task re-read after end success');
    assertEqual(state.observeOpen, 0, 'observation closed when task ends');
    assert((await page.locator('body').innerText()).includes('任务已完成'), 'completed word on the chrome');
    evidence.requestsAfterFlows = state.requests.filter((r) => r.method !== 'GET' || !r.path.startsWith('/api/local/')).map((r) => `${r.method} ${r.path}`);
    evidence.gets = { tasks: await count(state, 'GET', '/api/local/tasks'), detail: await count(state, 'GET', '/api/local/tasks/task-demo'), approvals: await count(state, 'GET', '/api/local/approvals'), operator: await count(state, 'GET', '/api/local/operator') };

    // 11) Auto task without a plan: flat cards, 已执行 N 次调用, never 3 / 5.
    await page.locator('[data-lf-task-picker]').click();
    await waitFor(() => page.locator('[data-lf-task-menu]').isVisible(), { label: 'task menu' });
    await page.locator('[data-lf-task-pick="task-auto"]').click();
    await waitFor(() => page.locator('[data-lf-ops-sub]').innerText().then((t) => t.includes('自动巡检测试')), { label: 'auto task selected' });
    await page.waitForTimeout(350);
    const autoText = await page.locator('[data-lf-ops]').innerText();
    assert(autoText.includes('已执行 2 次调用') && autoText.includes('0 个等待确认'), `auto summary: ${autoText.slice(0, 160)}`);
    assertEqual(await page.locator('[data-lf-plan]').count(), 0, 'no-plan task has no plan card');
    assert(!/3\s*\/\s*5/.test(autoText), 'no-plan task never shows a 3 / 5 fraction');
    assertEqual(await page.locator('[data-lf-ops] .step').count(), 2, 'auto task draws two flat call cards');
    const stageSub = await page.locator('[data-lf-stage-sub]').innerText();
    assert(/已执行 2 次调用/.test(stageSub), `auto stage sub: ${stageSub}`);
    await page.waitForTimeout(250);
    const autoStage = await boxOf('[data-lf-stage-surface]');
    const autoTerm = await boxOf('.win.terminal-win');
    assertEqual(await page.locator('.win.terminal-win').getAttribute('data-lf-win-box'), null, 'solo task Terminal keeps its automatic placement');
    assert(Math.abs(autoTerm.x - (autoStage.x + 20)) <= 2 && Math.abs(autoTerm.y - (autoStage.y + 20)) <= 2 && Math.abs(autoTerm.width - (autoStage.width - 40)) <= 2 && Math.abs(autoTerm.height - (autoStage.height - 104)) <= 2, `solo task Terminal fills the stage: ${JSON.stringify({ autoStage, autoTerm })}`);
    await page.screenshot({ path: path.join(evidenceDir, 'ai-auto-no-plan-1600x896.png') });
    evidence.auto = { sub: autoText.split('\n').slice(0, 4).join(' | ') };

    // 12) Long AI-ops history: the steps panel is the scroll region; chips keep their full
    // height and labels, the newest call is first and visible, new calls follow at the top, a
    // manual scroll down is not yanked back, and scrolling to the top resumes following.
    const longTrace = (index) => `tr-long-${index}`;
    for (let index = 1; index <= 60; index += 1) {
      emit(state, 'call.started', {
        trace: longTrace(index),
        task_id: 'task-auto',
        tool: 'terminal.write',
        title: `长操作 ${index}`,
        args_summary: `echo long-${index}`,
        started_at_ms: Date.now()
      });
    }
    const latestSel = `[data-lf-ops] .steps [data-lf-call="${longTrace(60)}"]`;
    await waitFor(async () => (await page.locator(latestSel).count()) === 1, { timeout: 12_000, label: 'long history newest card' });
    const readSteps = () => page.evaluate(() => {
      const el = document.querySelector('[data-lf-ops] .steps');
      if (el === null) return null;
      return {
        following: el.getAttribute('data-lf-ops-following'),
        scrollTop: el.scrollTop,
        scrollHeight: el.scrollHeight,
        clientHeight: el.clientHeight
      };
    });
    const pinnedToLatest = async () => {
      const value = await readSteps();
      return value !== null && value.following === 'true' && value.scrollTop <= 2;
    };
    await waitFor(pinnedToLatest, { label: 'long history pinned to newest call' });
    const historyOrder = await page.evaluate(() => [...document.querySelectorAll('[data-lf-ops] .steps [data-lf-call]')].map((el) => el.getAttribute('data-lf-call')));
    assertEqual(historyOrder[0], longTrace(60), `newest call is first in the AI-ops list: ${JSON.stringify(historyOrder.slice(0, 4))}`);
    assertEqual(historyOrder[historyOrder.length - 1], 'tr-a1', `oldest call is last in the AI-ops list: ${JSON.stringify(historyOrder.slice(-4))}`);
    assert(historyOrder.indexOf(longTrace(59)) < historyOrder.indexOf(longTrace(58)), 'newer calls list before older calls');
    const readChips = () => page.evaluate(() => {
      const wrap = document.querySelector('[data-lf-ops] .chips');
      if (wrap === null) return null;
      return {
        wrap: { height: wrap.getBoundingClientRect().height, scrollHeight: wrap.scrollHeight, clientHeight: wrap.clientHeight },
        items: [...wrap.querySelectorAll('.chip')].map((item) => ({
          text: item.textContent,
          height: item.getBoundingClientRect().height,
          scrollHeight: item.scrollHeight,
          clientHeight: item.clientHeight
        }))
      };
    });
    const assertChipsIntact = (chips, where) => {
      assert(chips !== null, `${where}: chips present`);
      assert(chips.items.length === 5, `${where}: five screen filters (All/Browser/Terminal/Files/Runs): ${JSON.stringify(chips.items.map((item) => item.text))}`);
      assert(chips.items[4].text.replace(/\s+/g, ' ').trim().startsWith('运行'), `${where}: the Runs filter is present: ${JSON.stringify(chips.items[4].text)}`);
      assert(chips.wrap.scrollHeight <= chips.wrap.clientHeight + 1, `${where}: chips row not clipped: ${JSON.stringify(chips.wrap)}`);
      for (const item of chips.items) {
        assert(item.height >= 20, `${where}: chip ${JSON.stringify(item.text)} keeps its height: ${JSON.stringify(item)}`);
        assert(item.scrollHeight <= item.clientHeight + 1, `${where}: chip ${JSON.stringify(item.text)} label fits inside the pill: ${JSON.stringify(item)}`);
      }
    };
    const chips1600 = await readChips();
    assertChipsIntact(chips1600, '1600');
    const stepsBox = await page.locator('[data-lf-ops] .steps').boundingBox();
    const latestBox = await page.locator(latestSel).boundingBox();
    const footBox = await page.locator('[data-lf-ops] .ops-foot').boundingBox();
    assert(stepsBox !== null && latestBox !== null && footBox !== null, 'long history boxes');
    assert(latestBox.y >= stepsBox.y - 1 && latestBox.y + latestBox.height <= stepsBox.y + stepsBox.height + 1, `newest card is inside the steps viewport: ${JSON.stringify({ stepsBox, latestBox })}`);
    assert(latestBox.y + latestBox.height <= footBox.y + 1, `steps never overlap the fixed footer: ${JSON.stringify({ latestBox, footBox })}`);
    const autoAfter = await page.locator('[data-lf-ops-sub]').innerText();
    assert(autoAfter.includes('62'), `long history count updates: ${autoAfter}`);

    // A manual scroll down pauses following; a new call at the top must not move the history
    // under the reader.
    await page.locator('[data-lf-ops] .steps').hover();
    await page.mouse.wheel(0, 6000);
    await waitFor(async () => (await readSteps())?.following === 'false', { label: 'manual scroll pauses follow' });
    const scrolledDown = await readSteps();
    assert(scrolledDown !== null && scrolledDown.scrollTop > 100, `manual scroll moves away from top: ${JSON.stringify(scrolledDown)}`);
    emit(state, 'call.started', {
      trace: longTrace(61),
      task_id: 'task-auto',
      tool: 'terminal.write',
      title: '长操作 61',
      args_summary: 'echo long-61',
      started_at_ms: Date.now()
    });
    await waitFor(async () => (await page.locator(`[data-lf-ops] .steps [data-lf-call="${longTrace(61)}"]`).count()) === 1, { timeout: 8_000, label: 'new call while scrolled down' });
    await page.waitForTimeout(200);
    const afterNewWhileDown = await readSteps();
    assert(afterNewWhileDown !== null && afterNewWhileDown.scrollTop > 100, `new call does not yank a scrolled-down history back to the top: ${JSON.stringify({ scrolledDown, afterNewWhileDown })}`);
    assert(afterNewWhileDown.following === 'false', 'follow stays paused while scrolled down');

    // Scrolling back to the top resumes following; the next call is pinned first and visible.
    await page.locator('[data-lf-ops] .steps').hover();
    await page.mouse.wheel(0, -12000);
    await waitFor(async () => (await readSteps())?.following === 'true', { label: 'returning to top resumes follow' });
    emit(state, 'call.started', {
      trace: longTrace(62),
      task_id: 'task-auto',
      tool: 'terminal.write',
      title: '长操作 62',
      args_summary: 'echo long-62',
      started_at_ms: Date.now()
    });
    const latest62 = `[data-lf-ops] .steps [data-lf-call="${longTrace(62)}"]`;
    await waitFor(async () => (await page.locator(latest62).count()) === 1, { timeout: 8_000, label: 'resumed follow call' });
    await waitFor(pinnedToLatest, { label: 'resumed follow pins newest call' });
    const resumedBox = await page.locator(latest62).boundingBox();
    const resumedStepsBox = await page.locator('[data-lf-ops] .steps').boundingBox();
    assert(resumedBox !== null && resumedStepsBox !== null && resumedBox.y >= resumedStepsBox.y - 1 && resumedBox.y + resumedBox.height <= resumedStepsBox.y + resumedStepsBox.height + 1, `resumed newest card is visible: ${JSON.stringify({ resumedBox, resumedStepsBox })}`);
    assert(resumedBox !== null && resumedStepsBox !== null && resumedBox.y - resumedStepsBox.y <= 90, `resumed newest card is at the top: ${JSON.stringify({ resumedBox, resumedStepsBox })}`);
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'ops-long-follow-1600x896.png') });
    const longHistory = { autoAfter, order: historyOrder.slice(0, 5), beforeScroll: await readSteps(), scrolledDown, afterNewWhileDown, resumed: await readSteps(), chips1600 };
    evidence.longHistory = longHistory;

    // Narrower desktop: chips may wrap, but must not clip; the page keeps no horizontal scroll.
    await page.setViewportSize({ width: 1200, height: 800 });
    await page.waitForTimeout(300);
    const chips1200 = await readChips();
    assertChipsIntact(chips1200, '1200');
    const narrowLong = await page.evaluate(() => ({
      sw: document.documentElement.scrollWidth,
      iw: innerWidth,
      following: document.querySelector('[data-lf-ops] .steps')?.getAttribute('data-lf-ops-following') ?? null,
      scrollTop: document.querySelector('[data-lf-ops] .steps')?.scrollTop ?? null
    }));
    assert(narrowLong.sw <= narrowLong.iw, `no horizontal scroll with long history at 1200: ${JSON.stringify(narrowLong)}`);
    assert(narrowLong.following === 'true' && narrowLong.scrollTop <= 2, `wide-to-1200 resize keeps the newest call at the top: ${JSON.stringify(narrowLong)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'ops-long-follow-1200x800.png') });
    evidence.longHistory.chips1200 = chips1200;

    // Stacked narrow layout (≤860): the whole ops pane is the scroll host; following still pins
    // the newest call at the top and the chips stay intact.
    await page.setViewportSize({ width: 760, height: 900 });
    await page.waitForTimeout(300);
    const chips760 = await readChips();
    assertChipsIntact(chips760, '760');
    await page.locator('[data-lf-ops]').evaluate((el) => {
      el.scrollTop = 0;
    });
    await waitFor(async () => (await readSteps())?.following === 'true', { label: 'narrow ops follow resumes at top' });
    emit(state, 'call.started', {
      trace: longTrace(63),
      task_id: 'task-auto',
      tool: 'terminal.write',
      title: '长操作 63',
      args_summary: 'echo long-63',
      started_at_ms: Date.now()
    });
    const narrowLatest = `[data-lf-ops] .steps [data-lf-call="${longTrace(63)}"]`;
    await waitFor(async () => (await page.locator(narrowLatest).count()) === 1, { timeout: 8_000, label: 'narrow follow call' });
    await page.waitForFunction(() => {
      const el = document.querySelector('[data-lf-ops]');
      return el !== null && el.scrollTop <= 2;
    }, null, { timeout: 8000 });
    const narrowLatestBox = await page.locator(narrowLatest).boundingBox();
    const narrowOpsBox = await page.locator('[data-lf-ops]').boundingBox();
    assert(narrowLatestBox !== null && narrowOpsBox !== null && narrowLatestBox.y >= narrowOpsBox.y - 1 && narrowLatestBox.y + narrowLatestBox.height <= narrowOpsBox.y + narrowOpsBox.height + 1, `narrow newest card is inside the ops pane: ${JSON.stringify({ narrowLatestBox, narrowOpsBox })}`);
    assert(narrowLatestBox !== null && narrowOpsBox !== null && narrowLatestBox.y - narrowOpsBox.y <= 160, `narrow newest card is at the top: ${JSON.stringify({ narrowLatestBox, narrowOpsBox })}`);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'ops-long-follow-760x900.png') });
    evidence.longHistory.chips760 = chips760;
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(300);
    await page.locator('[data-lf-ops] .steps').evaluate((el) => {
      el.scrollTop = 0;
    });
    await waitFor(pinnedToLatest, { label: 'desktop top restored' });

    // 13) Free window resize: 8 edge/corner handles resize inside the stage/minimum, the box
    // drags without snapping back, maximize removes the handles and restore keeps the box.
    const resizeStage = await boxOf('[data-lf-stage-surface]');
    const resizeRight = resizeStage.x + resizeStage.width;
    const resizeBottom = resizeStage.y + resizeStage.height;
    const readTerminalBox = async () => {
      const loc = page.locator(terminalSel);
      const attr = await loc.getAttribute('data-lf-win-box');
      const box = await loc.boundingBox();
      assert(box !== null, 'terminal window bounding box');
      return { attr, box };
    };
    const handleCenter = async (edge) => {
      const box = await page.locator(`${terminalSel} [data-lf-win-resize="${edge}"]`).boundingBox();
      assert(box !== null, `terminal ${edge} resize handle`);
      return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
    };
    const dragHandle = async (edge, toX, toY) => {
      const from = await handleCenter(edge);
      await page.mouse.move(from.x, from.y);
      await page.mouse.down();
      await page.mouse.move(toX, toY, { steps: 8 });
      await page.mouse.up();
      await page.waitForTimeout(180);
    };
    const termBefore = await readTerminalBox();
    assert(termBefore.attr === null, 'task-auto terminal starts on its CSS placement');
    assertEqual(await page.locator(`${terminalSel} [data-lf-win-resize]`).count(), 8, 'eight resize handles');
    const seStart = await handleCenter('se');
    await dragHandle('se', seStart.x + 20, seStart.y + 60);
    const termGrown = await readTerminalBox();
    assert(termGrown.attr !== null, 'resizing promotes the terminal to an explicit stage box');
    assert(Math.abs(termGrown.box.x - termBefore.box.x) <= 2 && Math.abs(termGrown.box.y - termBefore.box.y) <= 2, `SE resize keeps origin: ${JSON.stringify({ termBefore, termGrown })}`);
    assert(Math.abs(termGrown.box.width - termBefore.box.width - 20) <= 3 && Math.abs(termGrown.box.height - termBefore.box.height - 60) <= 3, `SE resize changes size: ${JSON.stringify({ termBefore, termGrown })}`);
    assertEqual(await page.locator(terminalSel).getAttribute('data-lf-win-offset'), '0,0', 'explicit box clears the drag offset');
    // SE shrunk past the NW corner stops at 240x160.
    await dragHandle('se', resizeStage.x + 40, resizeStage.y + 40);
    const termMin = await readTerminalBox();
    assert(Math.abs(termMin.box.width - 240) <= 2 && Math.abs(termMin.box.height - 160) <= 2, `minimum 240x160: ${JSON.stringify(termMin.box)}`);
    assert(Math.abs(termMin.box.x - termGrown.box.x) <= 2 && Math.abs(termMin.box.y - termGrown.box.y) <= 2, 'SE minimum keeps the origin');
    // SE grown past the stage edge stops inside the stage.
    await dragHandle('se', resizeRight - 2, resizeBottom - 2);
    const termMax = await readTerminalBox();
    assert(termMax.box.x + termMax.box.width <= resizeRight + 1 && termMax.box.y + termMax.box.height <= resizeBottom + 1, `stage clamps SE growth: ${JSON.stringify({ termMax, resizeStage })}`);
    assert(termMax.box.width > 300 && termMax.box.height > 400, `SE growth actually grows to the edge: ${JSON.stringify(termMax.box)}`);
    // A resized window drags as an explicit box and keeps its size.
    const barBox = await page.locator(`${terminalSel} [data-lf-win-drag="true"]`).boundingBox();
    assert(barBox !== null, 'terminal titlebar');
    await page.mouse.move(barBox.x + barBox.width / 2, barBox.y + barBox.height / 2);
    await page.mouse.down();
    await page.mouse.move(barBox.x + barBox.width / 2 - 12, barBox.y + barBox.height / 2 - 8, { steps: 8 });
    await page.mouse.up();
    await page.waitForTimeout(180);
    const termMoved = await readTerminalBox();
    assert(Math.abs(termMoved.box.x - (termMax.box.x - 12)) <= 3 && Math.abs(termMoved.box.y - (termMax.box.y - 8)) <= 3, `resized box drags: ${JSON.stringify({ termMax, termMoved })}`);
    assert(Math.abs(termMoved.box.width - termMax.box.width) <= 1 && Math.abs(termMoved.box.height - termMax.box.height) <= 1, `dragging keeps the resized size: ${JSON.stringify({ termMax, termMoved })}`);
    assert(Math.abs(termMoved.box.width - termMax.box.width) <= 2 && Math.abs(termMoved.box.height - termMax.box.height) <= 2, 'dragging the resized box does not change its size');
    // Maximize fills the stage and removes the handles; restore returns the resized box.
    await page.locator(`${terminalSel} [data-lf-win-max="true"]`).click();
    await waitFor(() => page.evaluate((selector) => document.querySelector(selector)?.getAttribute('data-lf-win-maximized') === 'true', terminalSel), { label: 'resized terminal maximizes' });
    const maxedBox = await boxOf(terminalSel);
    assert(Math.abs(maxedBox.x - resizeStage.x) <= 2 && Math.abs(maxedBox.y - resizeStage.y) <= 2 && Math.abs(maxedBox.width - resizeStage.width) <= 2 && Math.abs(maxedBox.height - resizeStage.height) <= 2, `maximized terminal fills the stage: ${JSON.stringify({ maxedBox, resizeStage })}`);
    assertEqual(await page.locator(`${terminalSel} [data-lf-win-resize]`).count(), 0, 'maximized window has no resize handles');
    await page.mouse.move(4, 4);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'desktop-resized-maximized-1600x896.png') });
    await page.locator(`${terminalSel} [data-lf-win-max="true"]`).click();
    await waitFor(() => page.evaluate((selector) => document.querySelector(selector)?.getAttribute('data-lf-win-maximized') === 'false', terminalSel), { label: 'resized terminal restores' });
    const termRestored = await readTerminalBox();
    assertEqual(termRestored.attr, termMoved.attr, 'restore keeps the resized box');
    assert(Math.abs(termRestored.box.x - termMoved.box.x) <= 2 && Math.abs(termRestored.box.y - termMoved.box.y) <= 2 && Math.abs(termRestored.box.width - termMoved.box.width) <= 2 && Math.abs(termRestored.box.height - termMoved.box.height) <= 2, `restored terminal matches resized box: ${JSON.stringify({ termMoved, termRestored })}`);
    assertEqual(await page.locator(`${terminalSel} [data-lf-win-resize]`).count(), 8, 'restored window gets its handles back');
    await page.mouse.move(4, 4);
    await page.waitForTimeout(200);
    await page.screenshot({ path: path.join(evidenceDir, 'desktop-resized-terminal-1600x896.png') });
    evidence.resize = { before: termBefore.box, grown: termGrown.box, min: termMin.box, max: termMax.box, moved: termMoved.box, maxed: maxedBox, restored: termRestored.box };

    // 13b) The terminal observation caption owns its own strip above the first terminal line.
    await page.locator(terminalSel).hover();
    await page.waitForTimeout(200);
    const captionBox = await page.locator(`${terminalSel} .obs-caption`).boundingBox();
    const firstLineBox = await page.locator(`${terminalSel} .term-body .tline`).first().boundingBox();
    assert(captionBox !== null && firstLineBox !== null, 'terminal observation caption and first line measured');
    assert(captionBox.y + captionBox.height <= firstLineBox.y + 1, `caption strip never covers terminal text: ${JSON.stringify({ captionBox, firstLineBox })}`);
    evidence.caption = { caption: captionBox, firstLine: firstLineBox };

    // 13b2) Collapsing the AI-ops pane widens the stage; a window resized to that wider edge
    // re-clamps when the pane expands again, and the slim strip keeps its expand toggle.
    const opsToggle = page.locator('[data-lf-ops-toggle]');
    const stageBeforeCollapse = await boxOf('[data-lf-stage-surface]');
    await opsToggle.click();
    await waitFor(async () => (await opsToggle.getAttribute('aria-expanded')) === 'false', { label: 'ops collapses' });
    await page.waitForTimeout(450);
    const stageWide = await boxOf('[data-lf-stage-surface]');
    const opsClosed = await boxOf('[data-lf-ops]');
    const toggleCollapsed = await opsToggle.boundingBox();
    assert(stageWide.width > stageBeforeCollapse.width + 100, `collapsing ops widens the stage: ${JSON.stringify({ stageBeforeCollapse, stageWide })}`);
    assert(opsClosed.width <= 48, `collapsed ops is a slim strip: ${JSON.stringify(opsClosed)}`);
    assert(toggleCollapsed !== null && toggleCollapsed.width > 0 && toggleCollapsed.height > 0, `collapsed strip keeps its expand toggle: ${JSON.stringify(toggleCollapsed)}`);
    await dragHandle('se', stageWide.x + stageWide.width - 2, stageWide.y + stageWide.height - 2);
    const termWide = await readTerminalBox();
    assert(termWide.attr !== null && termWide.box.width > termRestored.box.width + 100, `terminal resizes into the widened stage: ${JSON.stringify({ restored: termRestored.box, wide: termWide.box })}`);
    await opsToggle.click();
    await waitFor(async () => (await opsToggle.getAttribute('aria-expanded')) === 'true', { label: 'ops expands' });
    await page.waitForTimeout(550);
    const stageBack = await boxOf('[data-lf-stage-surface]');
    const opsBack = await boxOf('[data-lf-ops]');
    const termAfterExpand = await readTerminalBox();
    assert(Math.abs(stageBack.width - stageBeforeCollapse.width) <= 2, `expanding ops restores the stage width: ${JSON.stringify({ stageBeforeCollapse, stageBack })}`);
    assert(opsBack.width >= 200, `expanded ops restores its width: ${JSON.stringify(opsBack)}`);
    assert(termAfterExpand.attr !== termWide.attr, `expanding ops re-clamps the resized box: ${JSON.stringify({ wide: termWide.attr, after: termAfterExpand.attr })}`);
    assert(termAfterExpand.box.x >= stageBack.x - 2 && termAfterExpand.box.y >= stageBack.y - 2 && termAfterExpand.box.x + termAfterExpand.box.width <= stageBack.x + stageBack.width + 2 && termAfterExpand.box.y + termAfterExpand.box.height <= stageBack.y + stageBack.height + 2, `terminal fits the restored stage after ops expansion: ${JSON.stringify({ stageBack, box: termAfterExpand.box })}`);
    await page.screenshot({ path: path.join(evidenceDir, 'desktop-ops-collapse-clamp-1600x896.png') });
    evidence.opsCollapse = { stageBeforeCollapse, stageWide, opsClosed, termWide: termWide.box, stageBack, termAfterExpand: termAfterExpand.box };

    // 13c) Shrinking the viewport re-clamps the resized box into the smaller stage and keeps the
    // titlebar controls reachable. The narrow stack keeps the stage and Dock inside the viewport.
    const readStageTerminal = async () => {
      const stage = await boxOf('[data-lf-stage-surface]');
      const win = await boxOf(terminalSel);
      const attr = await page.locator(terminalSel).getAttribute('data-lf-win-box');
      const close = await page.locator(`${terminalSel} [data-lf-win-close="true"]`).boundingBox();
      const maximize = await page.locator(`${terminalSel} [data-lf-win-max="true"]`).boundingBox();
      const vp = await page.evaluate(() => ({ iw: innerWidth, ih: innerHeight, sw: document.documentElement.scrollWidth, sh: document.documentElement.scrollHeight }));
      return { stage, win, attr, close, maximize, vp };
    };
    const assertStageTerminal = (label, r) => {
      assert(r.win.x >= r.stage.x - 2 && r.win.y >= r.stage.y - 2 && r.win.x + r.win.width <= r.stage.x + r.stage.width + 2 && r.win.y + r.win.height <= r.stage.y + r.stage.height + 2, `${label}: terminal stays inside the stage: ${JSON.stringify(r)}`);
      assert(r.close !== null && r.close.x >= 0 && r.close.y >= 0 && r.close.x + r.close.width <= r.vp.iw && r.close.y + r.close.height <= r.vp.ih, `${label}: close control stays reachable: ${JSON.stringify(r.close)}`);
      assert(r.maximize !== null && r.maximize.x >= 0 && r.maximize.y >= 0 && r.maximize.x + r.maximize.width <= r.vp.iw && r.maximize.y + r.maximize.height <= r.vp.ih, `${label}: maximize control stays reachable: ${JSON.stringify(r.maximize)}`);
      assert(r.vp.sw <= r.vp.iw, `${label}: no horizontal page scroll: ${JSON.stringify(r.vp)}`);
      assert(r.stage.x + r.stage.width <= r.vp.iw + 1 && r.stage.y + r.stage.height <= r.vp.ih + 1, `${label}: stage fits the viewport: ${JSON.stringify(r.stage)}`);
    };
    await page.setViewportSize({ width: 900, height: 800 });
    await page.waitForTimeout(500);
    const shrunk900 = await readStageTerminal();
    assertStageTerminal('900x800', shrunk900);
    assert(shrunk900.attr !== null && shrunk900.attr !== termRestored.attr, `900x800 re-clamps the resized box: ${JSON.stringify({ before: termRestored.attr, after: shrunk900.attr })}`);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(500);
    const shrunk390 = await readStageTerminal();
    assertStageTerminal('390x844', shrunk390);
    await page.screenshot({ path: path.join(evidenceDir, 'window-clamped-390x844.png') });
    evidence.shrinkClamp = { at900: shrunk900, at390: shrunk390 };

    // 13d) Narrow stacked layout: the task menu stays inside and below the wrapped topbar; a task
    // switch followed by a burst of calls keeps the newest call pinned at the top (the scroll
    // event from the first pin must not pause following); a long unbroken task title truncates
    // and wraps without overflowing the topbar or the ops pane.
    const assertPopoverAt390 = async (selector, label, minWidth) => {
      const box = await page.locator(selector).boundingBox();
      const bar = await boxOf('[data-lf-topbar]');
      assert(box !== null && box.width >= minWidth, `${label} keeps its readable width: ${JSON.stringify(box)}`);
      assert(box.x >= 0 && box.x + box.width <= 390 && box.y >= 0 && box.y + box.height <= 844, `${label} fits the 390 viewport: ${JSON.stringify(box)}`);
      assert(box.y >= bar.y + bar.height - 1, `${label} sits below the wrapped topbar: ${JSON.stringify({ box, bar })}`);
    };
    await page.locator('[data-lf-avatar]').click();
    await waitFor(async () => (await page.locator('[data-lf-account-menu]').count()) === 1, { label: 'account menu opens at 390' });
    await assertPopoverAt390('[data-lf-account-menu]', 'account menu', 240);
    await page.locator('.d-pop-backdrop').click({ position: { x: 5, y: 500 } });
    await waitFor(async () => (await page.locator('[data-lf-account-menu]').count()) === 0, { label: 'account menu closes at 390' });
    // At 390 the labelled rail collapses to four 44px icon-only destinations, all inside the
    // viewport and still one-tap targets (there is no hidden "more" menu).
    const rail390 = await page.evaluate(() => {
      const rail = document.querySelector('[data-lf-rail]')?.getBoundingClientRect();
      const entries = [...document.querySelectorAll('[data-lf-rail] [data-lf-rail-btn]')].map((el) => {
        const r = el.getBoundingClientRect();
        return { key: el.getAttribute('data-lf-rail-btn'), x: r.x, y: r.y, w: r.width, h: r.height, label: (el.textContent ?? '').trim(), current: el.getAttribute('aria-current'), bg: getComputedStyle(el).backgroundColor };
      });
      return { rail: rail ? { x: rail.x, y: rail.y, w: rail.width, h: rail.height } : null, entries };
    });
    assert(rail390.rail !== null && rail390.rail.w >= 40 && rail390.rail.w <= 60, `narrow rail width: ${JSON.stringify(rail390.rail)}`);
    assertEqual(rail390.entries.length, 4, 'four rail destinations stay visible at 390');
    const currentAt390 = rail390.entries.filter((entry) => entry.current === 'page');
    assertEqual(currentAt390.length, 1, 'exactly one rail destination is current at 390');
    assertEqual(currentAt390[0].key, 'workbench', 'the workbench is current at 390');
    assertEqual(currentAt390[0].bg, 'rgb(18, 19, 24)', 'the current rail destination keeps its ink pill at 390');
    for (const entry of rail390.entries.filter((item) => item.current !== 'page')) assertEqual(entry.bg, 'rgba(0, 0, 0, 0)', `inactive rail entry ${entry.key} stays transparent at 390`);
    for (const entry of rail390.entries) {
      assert(entry.x >= 0 && entry.x + entry.w <= 390 && entry.y >= 0 && entry.y + entry.h <= 844, `rail entry ${entry.key} fits the 390 viewport: ${JSON.stringify(entry)}`);
      assert(entry.w >= 40 && entry.h >= 40, `rail entry ${entry.key} remains a 40px+ target at 390: ${JSON.stringify(entry)}`);
    }
    await page.screenshot({ path: path.join(evidenceDir, 'rail-390x844.png') });
    const pickTaskAt390 = async (id) => {
      await page.locator('[data-lf-task-picker]').click();
      await waitFor(async () => (await page.locator('[data-lf-task-menu]').count()) === 1, { label: `task menu for ${id}` });
      const menuBox = await page.locator('[data-lf-task-menu]').boundingBox();
      const barBox = await boxOf('[data-lf-topbar]');
      assert(menuBox !== null && menuBox.x >= 0 && menuBox.x + menuBox.width <= 390, `task menu fits the 390 viewport: ${JSON.stringify(menuBox)}`);
      assert(menuBox !== null && menuBox.y >= barBox.y + barBox.height - 1, `task menu sits below the wrapped topbar: ${JSON.stringify({ menuBox, barBox })}`);
      await page.locator(`[data-lf-task-pick="${id}"]`).click();
      await waitFor(async () => (await page.locator('[data-lf-ops-sub]').innerText()).includes(id === 'task-auto' ? '自动巡检测试' : '修复 checkout'), { label: `task ${id} selected at 390` });
      await page.waitForTimeout(250);
    };
    await pickTaskAt390('task-demo');
    await pickTaskAt390('task-auto');
    for (let i = 1; i <= 24; i += 1) {
      emit(state, 'call.started', {
        trace: `tr-mob-${i}`,
        task_id: 'task-auto',
        tool: 'terminal.write',
        title: `移动端操作 ${i}`,
        args_summary: `echo mob-${i}`,
        started_at_ms: Date.now()
      });
    }
    const mobileLatest = '[data-lf-call="tr-mob-24"]';
    await waitFor(async () => (await page.locator(mobileLatest).count()) === 1, { timeout: 10_000, label: 'mobile burst newest call' });
    await page.waitForFunction(() => {
      const ops = document.querySelector('[data-lf-ops]');
      const latest = document.querySelector('[data-lf-call="tr-mob-24"]');
      if (ops === null || latest === null) return false;
      const o = ops.getBoundingClientRect();
      const l = latest.getBoundingClientRect();
      return ops.scrollTop <= 2 && l.top >= o.top - 1 && l.bottom <= o.bottom + 1;
    }, null, { timeout: 8_000 });
    assertEqual(await page.locator('[data-lf-ops] .steps').getAttribute('data-lf-ops-following'), 'true', 'mobile burst keeps following the newest call');
    const mobileOpsBox = await boxOf('[data-lf-ops]');
    const mobileLatestBox = await page.locator(mobileLatest).boundingBox();
    assert(mobileLatestBox !== null && mobileLatestBox.y >= mobileOpsBox.y - 1 && mobileLatestBox.y + mobileLatestBox.height <= mobileOpsBox.y + mobileOpsBox.height + 1, `mobile newest call stays inside the ops pane: ${JSON.stringify({ mobileOpsBox, mobileLatestBox })}`);
    assert(mobileLatestBox !== null && mobileOpsBox !== null && mobileLatestBox.y - mobileOpsBox.y <= 300, `mobile newest call is pinned at the top of the ops pane: ${JSON.stringify({ mobileOpsBox, mobileLatestBox })}`);
    const longTitle = '自动巡检测试：检查所有本地终端输出并验证协议级模拟 https://example.invalid/very/long/unbroken/task/path';
    emit(state, 'task.updated', { task_id: 'task-auto', title: longTitle, updated_at_ms: Date.now() });
    await waitFor(async () => (await page.locator('[data-lf-task-chip]').innerText()).includes('检查所有本地终端输出'), { label: 'long mobile task title' });
    await page.waitForTimeout(300);
    const narrowOverflow = await page.evaluate(() => {
      const r = (selector) => {
        const el = document.querySelector(selector);
        if (el === null) return null;
        const b = el.getBoundingClientRect();
        return { x: b.x, y: b.y, right: b.right, bottom: b.bottom, sw: el.scrollWidth, cw: el.clientWidth };
      };
      return {
        iw: innerWidth, ih: innerHeight, sw: document.documentElement.scrollWidth,
        crumb: r('[data-lf-task-chip]'), topbar: r('[data-lf-topbar]'), ops: r('[data-lf-ops]'), sub: r('[data-lf-ops-sub]'),
        stage: r('[data-lf-stage-surface]'), dock: r('[data-lf-dock]')
      };
    });
    assert(narrowOverflow.sw <= narrowOverflow.iw, `no horizontal scroll at 390 with a long title: ${JSON.stringify(narrowOverflow)}`);
    assert(narrowOverflow.crumb !== null && narrowOverflow.crumb.x >= 0 && narrowOverflow.crumb.right <= narrowOverflow.iw + 1, `long task title stays inside the viewport: ${JSON.stringify(narrowOverflow.crumb)}`);
    assert(narrowOverflow.topbar !== null && narrowOverflow.topbar.sw <= narrowOverflow.topbar.cw + 1, `wrapped topbar does not overflow horizontally: ${JSON.stringify(narrowOverflow.topbar)}`);
    assert(narrowOverflow.sub !== null && narrowOverflow.sub.sw <= narrowOverflow.sub.cw + 1, `long unbroken title wraps inside the ops sub: ${JSON.stringify(narrowOverflow.sub)}`);
    assert(narrowOverflow.ops !== null && narrowOverflow.ops.sw <= narrowOverflow.ops.cw + 1, `long title does not widen the ops pane: ${JSON.stringify(narrowOverflow.ops)}`);
    assert(narrowOverflow.stage !== null && narrowOverflow.stage.bottom <= narrowOverflow.ih + 1, `stage fits the mobile viewport under a long title: ${JSON.stringify(narrowOverflow.stage)}`);
    assert(narrowOverflow.dock !== null && narrowOverflow.dock.bottom <= narrowOverflow.ih + 1, `Dock stays inside the mobile viewport: ${JSON.stringify(narrowOverflow.dock)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'ops-mobile-long-390x844.png') });
    const readMobileShell = () => page.evaluate(() => {
      const r = (selector) => {
        const el = document.querySelector(selector);
        if (el === null) return null;
        const b = el.getBoundingClientRect();
        return { x: b.x, y: b.y, w: b.width, h: b.height, right: b.right, bottom: b.bottom };
      };
      return { ops: r('[data-lf-ops]'), stage: r('[data-lf-stage-surface]'), toggle: r('[data-lf-ops-toggle]'), iw: innerWidth, ih: innerHeight };
    });
    await page.locator('[data-lf-ops-toggle]').click();
    await waitFor(async () => (await page.locator('[data-lf-ops-toggle]').getAttribute('aria-expanded')) === 'false', { label: 'mobile ops collapses' });
    await page.waitForTimeout(350);
    const mobileCollapsed = await readMobileShell();
    assert(mobileCollapsed.ops !== null && mobileCollapsed.ops.h <= 70, `mobile collapsed ops is a slim strip: ${JSON.stringify(mobileCollapsed)}`);
    assert(mobileCollapsed.toggle !== null && mobileCollapsed.toggle.w > 0 && mobileCollapsed.toggle.h > 0, `mobile collapsed strip keeps its expand toggle: ${JSON.stringify(mobileCollapsed.toggle)}`);
    assert(mobileCollapsed.stage !== null && mobileCollapsed.stage.bottom <= mobileCollapsed.ih + 1, `stage still fits after collapsing ops on mobile: ${JSON.stringify(mobileCollapsed)}`);
    await page.locator('[data-lf-ops-toggle]').click();
    await waitFor(async () => (await page.locator('[data-lf-ops-toggle]').getAttribute('aria-expanded')) === 'true', { label: 'mobile ops expands' });
    await page.waitForTimeout(350);
    const mobileExpanded = await readMobileShell();
    assert(mobileExpanded.ops !== null && mobileExpanded.ops.h > 100, `mobile expanded ops returns: ${JSON.stringify(mobileExpanded)}`);
    assert(mobileExpanded.stage !== null && mobileExpanded.stage.bottom <= mobileExpanded.ih + 1, `stage still fits after expanding ops on mobile: ${JSON.stringify(mobileExpanded)}`);
    evidence.mobile = { ops: mobileOpsBox, latest: mobileLatestBox, overflow: narrowOverflow, collapsed: mobileCollapsed, expanded: mobileExpanded };

    // final invariants
    assertEqual(await count(state, 'GET', '/events'), 1, 'still one /events SSE at the end');
    assert(state.cookies.length === 0, 'no cookies at the end');
    assert(external.length === 0, `no external requests at the end: ${external.join(',')}`);
    assertEqual(state.requests.filter((r) => r.path.startsWith('/api/group/fleet')).length >= 1, true, 'joined fixture reads Fleet once (not the local leg)');
    await page.waitForTimeout(300);
    const idleStart = state.requests.length;
    await page.waitForTimeout(900);
    // The local shell refreshes group membership every 20 s (GROUP_STATUS_REFRESH_MS); that one
    // legitimate read may land here once the leg is longer than 20 s. AI/task/approval/event
    // traffic must stay silent while idle.
    const lateRequests = state.requests.slice(idleStart);
    const unexpected = lateRequests.filter((r) => !(r.method === 'GET' && r.path === '/api/group/status'));
    const unexpectedText = unexpected.map((r) => `${r.method} ${r.path} ${r.status}`);
    assertEqual(unexpectedText.length, 0, `no AI/task requests while idle at the end: ${JSON.stringify(unexpectedText)}`);
    assert(consoleErrors.filter((e) => !/favicon|404|409/i.test(e)).length === 0, `no console errors: ${consoleErrors.join(' | ')}`);
    evidence.consoleErrors = consoleErrors;
    evidence.requests = state.requests.length;
    return evidence;
  } catch (error) {
    console.error('AI DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 900));
    console.error('AI DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('AI DEBUG reqs:', state.requests.slice(0, 20).map((r) => `${r.method} ${r.path} ${r.status}`).join(' | '));
    await page.screenshot({ path: '/tmp/gate-ai-fail.png' }).catch(() => {});
    throw error;
  } finally {
    await context.close();
    await fixture.close();
  }
}

// ── Task-window + local-tools layout leg ─────────────────────────────────────────────────────
// A task owns a Terminal session and one Run execution; its Files call and the local Runs history
// are local tools. The task stage shows only the task windows (no auto Files/Runs-history/Screen),
// the Run window is read-only and task-scoped, and the local tools sheet opens Files/Runs/Screen/
// Terminal explicitly. A second, local-only task proves an honest empty stage and call actions.
async function runLayoutLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true });
  state.layout = true;
  const t = state.at;
  state.demo.title = '检查构建与日志';
  state.demo.plan = ['读取工作区文件', '运行构建命令', '观察终端构建'];
  // Older runs + the current run, attributed the way the real runtime attributes them: a finished
  // call carries `run_id`, a run task session carries the opening call's trace, and a run frame
  // carries no call trace. The task Run window must still show one tab per execution.
  const olderRuns = Array.from({ length: 14 }, (_, index) => {
    const n = index + 1;
    const started = t - 20_000 + index * 1_000;
    return {
      runId: `run-layout-old-${n}`,
      started,
      session: { session_id: `run:run-layout-old-${n}`, kind: 'run', tool: 'runs.exec', state: 'closed', target: `run-layout-old-${n}`, call: `tr-lo-${n}`, started_at_ms: started + 400 },
      call: { trace: `tr-lo-${n}`, task_id: 'task-demo', tool: 'runs.exec', plan_step: 1, title: `运行旧命令 ${n}`, args_summary: `command=echo old-${n}`, state: 'done', started_at_ms: started, ended_at_ms: started + 350, ms: 350, run_id: `run-layout-old-${n}` }
    };
  });
  state.demo.sessions = [
    ...olderRuns.map((run) => run.session),
    { session_id: 'sess-files-1', kind: 'files', tool: 'files.list', state: 'open', started_at_ms: t - 9000 },
    { session_id: 'run:run-layout-1', kind: 'run', tool: 'runs.exec', state: 'open', target: 'run-layout-1', call: 'tr-l2', started_at_ms: t - 6000 },
    { session_id: 'sess-term-1', kind: 'terminal', tool: 'terminal.write', state: 'running', started_at_ms: t - 3000 }
  ];
  state.demo.calls = [
    ...olderRuns.map((run) => run.call),
    { trace: 'tr-l1', task_id: 'task-demo', tool: 'files.list', plan_step: 0, title: '读取工作区文件', args_summary: 'workspace root', state: 'done', started_at_ms: t - 9000, ended_at_ms: t - 8200, ms: 800, session_id: 'sess-files-1' },
    { trace: 'tr-l2', task_id: 'task-demo', tool: 'runs.exec', plan_step: 1, title: '运行构建命令', args_summary: 'npm run build', state: 'done', started_at_ms: t - 6000, ended_at_ms: t - 5500, ms: 500, run_id: 'run-layout-1' },
    { trace: 'tr-l3', task_id: 'task-demo', tool: 'terminal.write', plan_step: 2, title: '观察终端构建', args_summary: 'npm run build', state: 'running', started_at_ms: t - 3000, session_id: 'sess-term-1' }
  ];
  // No pending approval in this leg: the terminal height calculation then uses the full window.
  state.demo.approval = { ...state.demo.approval, state: 'approved' };
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, viewport: { width: 1600, height: 896 } });
  const evidence = {};
  const readLayout = () => page.evaluate(() => {
    const one = (selector) => {
      const el = document.querySelector(selector);
      if (el === null) return null;
      const r = el.getBoundingClientRect();
      return { x: r.x, y: r.y, w: r.width, h: r.height, right: r.right, bottom: r.bottom };
    };
    const attr = (kind, name) => document.querySelector(`[data-lf-window="${kind}"]`)?.getAttribute(name) ?? null;
    const win = (kind) => ({
      box: one(`[data-lf-window="${kind}"]`),
      tile: attr(kind, 'data-lf-win-tile'),
      explicit: attr(kind, 'data-lf-win-box'),
      offset: attr(kind, 'data-lf-win-offset')
    });
    return {
      viewport: { w: innerWidth, h: innerHeight },
      stage: one('[data-lf-stage-surface]'),
      browser: one('[data-lf-window="browser"]'),
      files: win('files'),
      runs: win('runs'),
      terminal: win('terminal'),
      screen: win('screen'),
      tabs: [...document.querySelectorAll('[data-lf-window-tab]')].map((el) => el.getAttribute('data-lf-window-tab')),
      dock: [...document.querySelectorAll('[data-lf-dock-btn]')].map((el) => el.getAttribute('data-lf-dock-btn')),
      localToolsOpen: document.querySelector('[data-lf-local-tools-open]') !== null
    };
  });
  const assertTaskTiled = (layout, where, wide) => {
    const { stage, runs, terminal } = layout;
    assert(stage !== null, `${where}: stage measured`);
    for (const [kind, entry] of [['runs', runs], ['terminal', terminal]]) {
      const box = entry.box;
      assert(box !== null, `${where}: ${kind} window present`);
      assert(entry.tile !== null, `${where}: ${kind} carries an automatic tile: ${JSON.stringify(entry)}`);
      assertEqual(entry.explicit, null, `${where}: ${kind} start box is still automatic`);
      assertEqual(entry.offset, '0,0', `${where}: ${kind} starts untranslated`);
      assert(box.x >= stage.x - 1 && box.y >= stage.y - 1, `${where}: ${kind} inside stage top-left: ${JSON.stringify({ stage, box })}`);
      assert(box.right <= stage.right + 2 && box.bottom <= stage.bottom + 2, `${where}: ${kind} inside stage bottom-right: ${JSON.stringify({ stage, box })}`);
    }
    assertEqual(layout.browser, null, `${where}: no Browser window is invented`);
    assertEqual(layout.files.box, null, `${where}: a Files call does not open a task window`);
    assertEqual(layout.screen.box, null, `${where}: no Screen window is invented`);
    const overlapX = Math.min(runs.box.right, terminal.box.right) - Math.max(runs.box.x, terminal.box.x);
    const overlapY = Math.min(runs.box.bottom, terminal.box.bottom) - Math.max(runs.box.y, terminal.box.y);
    assert(!(overlapX > 0.5 && overlapY > 0.5), `${where}: Run and Terminal overlap: ${JSON.stringify({ runs: runs.box, terminal: terminal.box })}`);
    assert(terminal.box.x >= runs.box.right + 8, `${where}: Terminal sits right of the Run window`);
    assert(Math.abs(terminal.box.y - runs.box.y) <= 2 && Math.abs(terminal.box.bottom - runs.box.bottom) <= 2, `${where}: Run and Terminal share the tile height`);
    assert(runs.box.w >= (wide ? 1400 : 650), `${where}: Run window uses the stage width: ${runs.box.w}`);
    assert(terminal.box.w >= 370 && terminal.box.w <= 530, `${where}: Terminal column width: ${terminal.box.w}`);
    assert(terminal.box.h >= (wide ? 1000 : 600), `${where}: Terminal uses the stage height: ${terminal.box.h}`);
    assert(stage.right - terminal.box.right >= 15 && stage.right - terminal.box.right <= 30, `${where}: Terminal keeps the stage's right margin`);
  };
  const terminalLineCount = () => page.locator('[data-lf-window="terminal"] .term-body .obs-lines .tline').count();
  const readSheet = () => page.evaluate(() => {
    const one = (selector) => {
      const el = document.querySelector(selector);
      if (el === null) return null;
      const r = el.getBoundingClientRect();
      return { x: r.x, y: r.y, w: r.width, h: r.height, right: r.right, bottom: r.bottom };
    };
    const body = one('.d-local-tools-body');
    const pageEl = one('.d-local-tools-body .files-page, .d-local-tools-body .runs-page');
    const workarea = one('.d-local-tools-body .files-workarea, .d-local-tools-body .runs-workarea');
    const list = one('.d-local-tools-body .files-list, .d-local-tools-body .runs-history');
    return {
      sheet: one('.d-local-tools-sheet'),
      body,
      page: pageEl,
      workarea,
      list,
      actionsVisible: document.querySelector('.d-local-tools-body .page-actions') !== null,
      refreshVisible: [...document.querySelectorAll('.d-local-tools-body .page-actions button')].some((el) => {
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0;
      })
    };
  });

  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-window="terminal"]').count().then((count) => count === 1), { label: 'Terminal window opens for the task session' });
    await waitFor(() => page.locator('[data-lf-window="runs"]').count().then((count) => count === 1), { label: 'Run window opens for the task run' });
    await waitFor(() => page.locator('[data-lf-window="files"]').count().then((count) => count === 0), { label: 'Files call does not open a task window' });
    await waitFor(async () => (await page.locator('[data-lf-window="runs"]').innerText()).includes('built in 4.20s'), { label: 'Run window shows the task run command tail' });
    await waitFor(async () => (await page.locator('[data-lf-window="runs"]').innerText()).includes('/home/operator/project'), { label: 'Run window reads the task run record' });
    await waitFor(async () => (await page.locator('[data-lf-window="terminal"]').innerText()).includes('transformed module 54/54'), { label: 'Terminal observation shows its newest lines' });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(300);

    const first = await readLayout();
    assertEqual(first.tabs.join(','), 'terminal,runs', 'task window tabs are Terminal and the task Run only');
    assertEqual(first.dock.join(','), 'terminal,runs,mission', 'task Dock carries only the task windows and Mission Control');
    assert(first.localToolsOpen, 'the stagebar exposes Local tools while a task runs');
    assertTaskTiled(first, '1600x896', false);
    const runText1600 = await page.locator('[data-lf-window="runs"]').innerText();
    for (const needle of ['运行 #15', 'npm run build', '已完成', 'exit 0', '42 ms', '/home/operator/project', 'built in 4.20s', '在 Runs 中查看记录']) {
      assert(runText1600.includes(needle), `Run window text ${JSON.stringify(needle)}: ${runText1600.slice(0, 400)}`);
    }
    const runTabs = await page.evaluate(() => {
      const wrap = document.querySelector('[data-lf-window="runs"] [data-lf-task-run-tabs]');
      if (wrap === null) return null;
      const tabs = [...wrap.querySelectorAll('[data-lf-task-run-tab]')];
      const active = tabs.find((tab) => tab.getAttribute('aria-selected') === 'true') ?? null;
      const wrapBox = wrap.getBoundingClientRect();
      const activeBox = active?.getBoundingClientRect() ?? null;
      return {
        labels: tabs.map((tab) => tab.textContent),
        ids: tabs.map((tab) => tab.getAttribute('data-lf-task-run-tab')),
        selected: active?.getAttribute('data-lf-task-run-tab') ?? null,
        selectedVisible: activeBox !== null
          && activeBox.left >= wrapBox.left - 1 && activeBox.right <= wrapBox.right + 1
          && activeBox.top >= wrapBox.top - 1 && activeBox.bottom <= wrapBox.bottom + 1,
        scrollWidth: wrap.scrollWidth,
        clientWidth: wrap.clientWidth,
        height: wrapBox.height
      };
    });
    assert(runTabs !== null, 'the Run window renders its run tabs');
    assertEqual(runTabs.labels.length, 15, `one tab per run execution: ${JSON.stringify(runTabs.labels)}`);
    assertEqual(runTabs.labels.join('|'), Array.from({ length: 15 }, (_, index) => `运行 #${index + 1}`).join('|'), 'tabs are compact numbered labels');
    assert(runTabs.labels.every((label) => !label.includes('run-')), 'tabs never repeat raw run ids');
    assertEqual(runTabs.selected, 'run-layout-1', 'the newest run is selected by default');
    assert(runTabs.selectedVisible, `the selected run tab is inside the visible strip: ${JSON.stringify(runTabs)}`);
    assert(runTabs.scrollWidth <= runTabs.clientWidth + 1, `run tabs wrap instead of overflowing horizontally: ${JSON.stringify(runTabs)}`);
    assertEqual(await page.locator('[data-lf-window="runs"]').getAttribute('data-lf-readonly'), 'true', 'the task Run window is read-only');
    const lines1600 = await terminalLineCount();
    const expected1600 = Math.max(1, Math.min(80, Math.floor((first.terminal.box.h - 34 - 28 - 10 - 6) / 19)));
    assert(Math.abs(lines1600 - expected1600) <= 2, `1600 terminal fills its tiled height with newest lines: expected ~${expected1600}, got ${lines1600} (h=${first.terminal.box.h})`);
    const beforeSheet = [...new Set(state.mcpBodies.filter((body) => body?.method === 'tools/call').map((body) => body.params?.name))];
    assert(beforeSheet.includes('runs.get'), `task Run record read through runs.get: ${JSON.stringify(beforeSheet)}`);
    assert(!beforeSheet.includes('files.list'), `no Files read before the local tool opens: ${JSON.stringify(beforeSheet)}`);
    assert(!beforeSheet.includes('runs.list'), `no machine Runs history read before the local tool opens: ${JSON.stringify(beforeSheet)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'layout-task-run-terminal-1600x896.png') });
    evidence['1600'] = { layout: first, runText: runText1600.slice(0, 300), terminalLines: lines1600, beforeSheet };

    // Topbar menu keyboard (P1): opens onto its first item, ArrowDown moves, Escape closes the
    // menu before the global shortcut could pause the running task, and focus returns to the avatar.
    const pausePostsBeforeMenu = state.requests.filter((r) => r.method === 'POST' && r.path.startsWith('/api/local/operator/pause')).length;
    await page.locator('[data-lf-avatar]').click();
    await page.locator('[data-lf-account-menu]').waitFor({ state: 'visible' });
    await waitFor(async () => (await page.evaluate(() => document.activeElement?.getAttribute('role'))) === 'menuitem', { label: 'account menu focuses its first item' });
    const firstMenuTarget = await page.evaluate(() => document.activeElement?.getAttribute('data-lf-open-access') ?? null);
    await page.keyboard.press('ArrowDown');
    await waitFor(async () => (await page.evaluate(() => document.activeElement?.getAttribute('data-lf-open-access') ?? null)) !== firstMenuTarget, { label: 'ArrowDown moves the account menu focus' });
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-account-menu]').count()) === 0, { label: 'Escape closes the account menu' });
    await waitFor(async () => (await page.evaluate(() => document.activeElement?.getAttribute('data-lf-avatar'))) === 'true', { label: 'account menu returns focus to the avatar' });
    assertEqual(state.requests.filter((r) => r.method === 'POST' && r.path.startsWith('/api/local/operator/pause')).length, pausePostsBeforeMenu, 'Escape in the topbar menu never pauses the running task');
    assert(await page.locator('[data-lf-pause="true"]').isVisible(), 'the running task still offers Pause after closing the menu');
    await page.waitForTimeout(150);

    // The operator's wide desktop: the Run window takes the left column, Terminal the right.
    await page.setViewportSize({ width: 2560, height: 1440 });
    await waitFor(async () => {
      const layout = await readLayout();
      return layout.runs.box !== null && layout.terminal.box !== null && layout.runs.box.w >= 1400
        && Math.abs(layout.runs.box.y - layout.terminal.box.y) <= 2;
    }, { label: 'wide viewport gives the Run window the wide left column' });
    await page.waitForTimeout(350);
    const wide = await readLayout();
    assertTaskTiled(wide, '2560x1440', true);
    const lines2560 = await terminalLineCount();
    const expected2560 = Math.max(1, Math.min(80, Math.floor((wide.terminal.box.h - 34 - 28 - 10 - 6) / 19)));
    assert(Math.abs(lines2560 - expected2560) <= 3, `wide terminal fills its taller tile: expected ~${expected2560}, got ${lines2560} (h=${wide.terminal.box.h})`);
    await page.screenshot({ path: path.join(evidenceDir, 'layout-task-run-terminal-2560x1440.png') });
    evidence['2560'] = { layout: wide, terminalLines: lines2560 };

    // Back to 1600: explicit tiles recompute, no stale wide box remains.
    await page.setViewportSize({ width: 1600, height: 896 });
    await waitFor(async () => {
      const layout = await readLayout();
      return layout.runs.box !== null && layout.terminal.box !== null && layout.runs.box.w < 900
        && Math.abs(layout.terminal.box.y - layout.runs.box.y) <= 2;
    }, { label: 'narrowing re-tiles the Run and Terminal windows' });
    await page.waitForTimeout(300);
    const back = await readLayout();
    assertTaskTiled(back, '1600x896 after wide', false);

    // ── Local tools sheet: Files, Runs and Screen stay outside the task stage ────────────────
    await page.locator('[data-lf-local-tools-open]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'visible' });
    assertEqual(await page.locator('.d-local-tool-tab').allInnerTexts().then((items) => items.join(',')), 'Terminal,Files,Runs,Screen', 'local tools sheet carries this machine\'s four interactive tools');
    const windowTabsWhileSheet = await page.locator('[data-lf-window-tab]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-window-tab')));
    assertEqual(windowTabsWhileSheet.join(','), 'terminal,runs', 'opening local tools does not add Files/Runs/Screen task tabs');
    await page.locator('[data-lf-local-tools-tab="files"]').click();
    await waitFor(async () => (await page.locator('.d-local-tools-body .files-page').innerText()).includes('notes.txt'), { label: 'local Files tool lists the workspace root' });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(250);
    const filesSheet = await readSheet();
    assert(filesSheet.body !== null && filesSheet.page !== null && filesSheet.workarea !== null, `Files sheet layout measured: ${JSON.stringify(filesSheet)}`);
    assert(filesSheet.actionsVisible && filesSheet.refreshVisible, `Files actions (Refresh/Root) are visible inside the local tool: ${JSON.stringify(filesSheet)}`);
    assert(filesSheet.workarea.bottom >= filesSheet.body.bottom - 24, `Files workarea fills the sheet height: ${JSON.stringify(filesSheet)}`);
    assert(filesSheet.workarea.h >= filesSheet.body.h * 0.62, `Files workarea uses the available height: ${JSON.stringify(filesSheet)}`);
    assert(filesSheet.workarea.w >= filesSheet.body.w - 36, `Files workarea uses the available width: ${JSON.stringify(filesSheet)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'local-tools-files-1600x896.png') });
    evidence.filesSheet = filesSheet;

    await page.locator('[data-lf-local-tools-tab="runs"]').click();
    await waitFor(async () => (await page.locator('.d-local-tools-body .runs-page').innerText()).includes('npm run build'), { label: 'local Runs tool lists the machine history' });
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(250);
    const runsSheet = await readSheet();
    assert(runsSheet.body !== null && runsSheet.workarea !== null, `Runs sheet layout measured: ${JSON.stringify(runsSheet)}`);
    assert(runsSheet.actionsVisible && runsSheet.refreshVisible, `Runs actions (Refresh/Run a command) are visible inside the local tool: ${JSON.stringify(runsSheet)}`);
    assert(runsSheet.workarea.bottom >= runsSheet.body.bottom - 24, `Runs workarea fills the sheet height: ${JSON.stringify(runsSheet)}`);
    assert(runsSheet.workarea.h >= runsSheet.body.h * 0.62, `Runs workarea uses the available height: ${JSON.stringify(runsSheet)}`);
    await page.screenshot({ path: path.join(evidenceDir, 'local-tools-runs-1600x896.png') });
    evidence.runsSheet = runsSheet;
    const historyButton = page.locator('.d-local-tools-body .runs-history .runs-open').first();
    await historyButton.click();
    await waitFor(async () => (await page.locator('.d-local-tools-body .runs-detail').innerText()).includes('/home/operator/project'), { label: 'choosing a run opens its record in the local Runs tool' });
    await page.waitForTimeout(150);
    await page.screenshot({ path: path.join(evidenceDir, 'local-tools-runs-record-1600x896.png') });
    const reasons = [...new Set(state.mcpBodies.filter((body) => body?.method === 'tools/call').map((body) => body.params?.name))];
    for (const tool of ['runs.get', 'files.list', 'runs.list']) assert(reasons.includes(tool), `local-tools path used ${tool}: ${JSON.stringify(reasons)}`);
    await page.locator('[data-lf-local-tools-close]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'detached' });
    assertEqual((await readLayout()).tabs.join(','), 'terminal,runs', 'closing local tools leaves the task windows unchanged');

    // ── Sidebar call actions: Files opens local Files; the runs.exec card reopens the task Run ──
    assertEqual(await page.locator('[data-lf-step="0"] [data-lf-action="files"]').count(), 1, 'the files.list step offers a local Files action');
    assertEqual(await page.locator('[data-lf-step="1"] [data-lf-action="run"]').count(), 1, 'the runs.exec step offers the task Run action');
    assertEqual(await page.locator('[data-lf-step="2"] [data-lf-action]').count(), 0, 'the terminal step has no local tool action');
    await page.locator('[data-lf-step="0"] [data-lf-action="files"]').click();
    await waitFor(async () => (await page.locator('.d-local-tools-body .files-page').innerText()).includes('notes.txt'), { label: 'the Files call action opens the local Files tool directly' });
    assertEqual(await page.locator('[data-lf-window="files"]').count(), 0, 'the Files call action still opens no task window');
    await page.locator('[data-lf-local-tools-close]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'detached' });

    await page.locator('[data-lf-window="runs"] [data-lf-win-close="true"]').click();
    await waitFor(() => page.locator('[data-lf-window="runs"]').count().then((count) => count === 0), { label: 'the task Run window closes' });
    await page.locator('[data-lf-step="1"] [data-lf-action="run"]').click();
    await waitFor(() => page.locator('[data-lf-window="runs"]').count().then((count) => count === 1), { label: 'the runs.exec call action reopens the task Run window' });
    await waitFor(async () => (await page.locator('[data-lf-window="runs"]').innerText()).includes('built in 4.20s'), { label: 'reopened Run window shows the task tail again' });
    await page.waitForTimeout(250);
    assertEqual(await page.locator('[data-lf-follow]').getAttribute('aria-checked'), 'false', 'focusing the task Run turns follow off');
    assertEqual(await page.locator('[data-lf-window="runs"]').getAttribute('data-lf-win-active'), 'true', 'the reopened Run window is active');
    await waitFor(async () => {
      const layout = await readLayout();
      return layout.runs.box !== null && layout.terminal.box !== null && layout.runs.tile !== null && Math.abs(layout.runs.box.w - back.runs.box.w) <= 4;
    }, { label: 'the reopened Run window is tiled with Terminal again' });

    // Dragging a tiled Run window offsets it inside its tile; dragging back restores the tile.
    const runBar = await page.locator('[data-lf-window="runs"] [data-lf-win-drag="true"]').boundingBox();
    assert(runBar !== null, 'Run title bar measured');
    await page.mouse.move(runBar.x + runBar.width / 2, runBar.y + runBar.height / 2);
    await page.mouse.down();
    await page.mouse.move(runBar.x + runBar.width / 2 + 24, runBar.y + runBar.height / 2 + 16, { steps: 5 });
    await page.mouse.up();
    await page.waitForTimeout(120);
    const dragged = await readLayout();
    assertEqual(dragged.runs.offset, '24,16', 'drag offset on the tiled Run window');
    assertEqual(dragged.runs.explicit, null, 'dragging a tiled Run window keeps its automatic placement');
    assert(dragged.runs.tile !== null, 'dragging a tiled Run window keeps its tile');
    const bar2 = await page.locator('[data-lf-window="runs"] [data-lf-win-drag="true"]').boundingBox();
    await page.mouse.move(bar2.x + bar2.width / 2, bar2.y + bar2.height / 2);
    await page.mouse.down();
    await page.mouse.move(bar2.x + bar2.width / 2 - 24, bar2.y + bar2.height / 2 - 16, { steps: 5 });
    await page.mouse.up();
    await page.waitForTimeout(120);
    assertEqual((await readLayout()).runs.offset, '0,0', 'tiled Run window returns to its tile');

    // The Run window's link opens the local Runs record focused on that run id.
    await page.locator('[data-lf-task-run-open-runs]').click();
    await waitFor(async () => {
      const body = page.locator('.d-local-tools-body[data-lf-local-tools-body="runs"]');
      return (await body.count()) === 1 && (await body.innerText()).includes('/home/operator/project');
    }, { label: 'the Run window link opens the local Runs tool focused on the run record' });
    assertEqual(await page.locator('.d-local-tool-tab[aria-selected="true"]').innerText(), 'Runs', 'the Run link selects the Runs tab');
    await page.waitForTimeout(200);
    await page.locator('[data-lf-local-tools-close]').click();
    await page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'detached' });

    // ── 本机 pages: inline tools / machine pages (2.2.8 design completion) ────────────────────
    await page.locator('[data-lf-rail-btn="machine"]').click();
    await page.locator('[data-lf-page="machine"]').waitFor({ state: 'visible' });
    await waitFor(async () => await page.locator('[data-lf-tool-row="files.list"]').isVisible(), { label: '本机 · 工具 catalogue rows' });
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'machine', 'rail marks 本机');
    assertEqual(await page.locator('[data-lf-page-tab="tools"]').getAttribute('aria-selected'), 'true', 'tools tab selected');
    assertEqual(await page.locator('[data-lf-aux-sheet]').count(), 0, '本机 is a page, not an auxiliary sheet');
    assertEqual(await page.locator('[data-lf-fleet-sheet]').count(), 0, 'no Fleet sheet');
    await waitFor(async () => await page.locator('[data-lf-plugin-row="git"]').isVisible(), { label: 'installed plugin row' });
    await waitFor(async () => await page.locator('[data-lf-memory-row="mem-1"]').isVisible(), { label: 'editable memory row' });
    await waitFor(async () => (await page.locator('[data-lf-page-tab="tools"]').innerText()).includes('10'), { label: '工具 tab carries the real loaded tool count' });
    const toolsPageText = await page.locator('[data-lf-page="machine"]').innerText();
    for (const needle of ['工具目录', '已安装插件', '长期记忆', '可检索、编辑或删除', 'core 38', 'full', '22', 'Workspace conventions', 'Git tools']) assert(toolsPageText.includes(needle), `本机 · 工具 text ${JSON.stringify(needle)}`);
    assert(!toolsPageText.includes('只读检索'), 'the old read-only memory copy is gone');
    assert((await page.locator('[data-lf-tools-subtitle="true"]').innerText()).includes('core 38'), 'tools subtitle names core/full composition without claiming a loaded total');
    assertEqual(await page.locator('[data-lf-tool-row="files.list"] [data-lf-tool-tag="read"]').count(), 1, 'files.list is tagged read-only');
    // Files is open by default; Terminal/Runs start collapsed and expand independently.
    assertEqual(await page.locator('[data-lf-tool-row="runs.exec"]').count(), 0, 'collapsed Runs group keeps its rows hidden');
    await page.locator('[data-lf-tool-group-toggle="terminal"]').click();
    await waitFor(async () => await page.locator('[data-lf-tool-row="terminal.write"]').isVisible(), { label: 'terminal tool group expands' });
    assertEqual(await page.locator('[data-lf-tool-row="terminal.write"] [data-lf-tool-tag="ask"]').count(), 1, 'terminal.write is tagged needs approval');
    assertEqual(await page.locator('[data-lf-tool-row="runs.exec"]').count(), 0, 'Runs stays collapsed after expanding Terminal');
    assertEqual(await page.locator('[data-lf-memory-edit="mem-1"]').count(), 1, 'memory edit control present');
    assertEqual(await page.locator('[data-lf-memory-delete="mem-1"]').count(), 1, 'memory delete control present');
    assertEqual(await page.locator('[data-lf-memory-add="true"]').count(), 1, 'memory add control present');
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'machine-tools-1600x896.png') });

    // Plugin inspect + logs read the real manifest/lines through plugins.inspect / plugins.logs.
    await page.locator('[data-lf-plugin-inspect="git"]').click();
    await waitFor(async () => await page.locator('[data-lf-plugin-inspect-result="git"]').isVisible(), { label: 'plugin manifest inspect' });
    const manifestText = await page.locator('[data-lf-plugin-inspect-result="git"]').innerText();
    for (const needle of ['Git tools', '0.4.1']) assert(manifestText.includes(needle), `plugin manifest text ${JSON.stringify(needle)}: ${manifestText.slice(0, 200)}`);
    await page.locator('[data-lf-plugin-logs="git"]').click();
    await waitFor(async () => await page.locator('[data-lf-plugin-logs-lines="git"]').isVisible(), { label: 'plugin log lines' });
    assert((await page.locator('[data-lf-plugin-logs-lines="git"]').innerText()).includes('loaded 3 tools'), 'plugin logs show the real line');
    await page.locator('[data-lf-plugin-detail-close="git"]').click();
    await waitFor(async () => (await page.locator('[data-lf-plugin-detail="git"]').count()) === 0, { label: 'plugin detail closes' });
    assertEqual(state.pluginCalls.map((call) => call.tool).join(','), 'plugins.inspect,plugins.logs', 'plugin inspect/logs hit the machine tools');

    // Memory edit: memory.update -> real list re-read -> updated row and notice.
    await page.locator('[data-lf-memory-edit="mem-1"]').click();
    await page.locator('[data-lf-memory-edit-form="mem-1"]').waitFor({ state: 'visible' });
    await page.fill('[data-lf-memory-edit-text="mem-1"]', 'Workspace conventions: run npm run build before committing; keep commits in English.');
    await page.locator('[data-lf-memory-edit-save="mem-1"]').click();
    await waitFor(async () => (await page.locator('[data-lf-memory-edit-form="mem-1"]').count()) === 0, { label: 'memory edit form closes after save' });
    await waitFor(async () => (await page.locator('[data-lf-memory-row="mem-1"]').innerText()).includes('npm run build'), { label: 'edited memory row shows saved text' });
    await waitFor(async () => (await page.locator('[data-lf-memory-notice="true"]').innerText()).includes('已保存记忆'), { label: 'memory save notice' });
    assert(state.memory.find((entry) => entry.id === 'mem-1')?.text.includes('npm run build') === true, 'memory.update persisted to the machine store');

    // Memory add: memory.append -> new row; then delete mem-2 with confirmation.
    await page.locator('[data-lf-memory-add="true"]').click();
    await page.locator('[data-lf-memory-add-form="true"]').waitFor({ state: 'visible' });
    await page.fill('[data-lf-memory-add-text="true"]', 'Gate note: capture evidence before tagging.');
    await page.fill('[data-lf-memory-add-tags="true"]', 'release, gate');
    await page.locator('[data-lf-memory-add-submit="true"]').click();
    await waitFor(async () => (await page.locator('[data-lf-memory-notice="true"]').innerText()).includes('已添加记忆'), { label: 'memory add notice' });
    await waitFor(async () => (await page.locator('[data-lf-memory-row]').count()) === 3, { label: 'added memory row appears' });
    assertEqual(state.memory.length, 3, 'memory.append added one record');
    assert((await page.locator('[data-lf-page="machine"]').innerText()).includes('Gate note: capture evidence before tagging.'), 'new memory text visible');
    await page.locator('[data-lf-memory-delete="mem-2"]').click();
    await page.locator('[data-lf-memory-delete-confirm="mem-2"]').waitFor({ state: 'visible' });
    await page.locator('[data-lf-memory-delete-confirm="mem-2"]').click();
    await waitFor(async () => (await page.locator('[data-lf-memory-notice="true"]').innerText()).includes('已删除记忆'), { label: 'memory delete notice' });
    await waitFor(async () => (await page.locator('[data-lf-memory-row="mem-2"]').count()) === 0, { label: 'deleted memory row disappears' });
    assertEqual(state.memory.length, 2, 'memory.delete removed one record');
    await page.waitForTimeout(150);
    await page.screenshot({ path: path.join(evidenceDir, 'machine-tools-memory-1600x896.png') });

    // Narrow screenshots + touch targets on the 工具 page (≤620 all visible controls >= 40px tall).
    for (const [width, height, name] of [[1200, 800, 'machine-tools-1200x800.png'], [760, 900, 'machine-tools-760x900.png'], [390, 844, 'machine-tools-390x844.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(300);
      const overflow = await page.evaluate(() => ({ doc: document.documentElement.scrollWidth - window.innerWidth, body: document.body.scrollWidth - window.innerWidth }));
      assert(overflow.doc <= 1 && overflow.body <= 1, `no 工具 overflow at ${width}: ${JSON.stringify(overflow)}`);
      await page.screenshot({ path: path.join(evidenceDir, name) });
      if (width === 390) {
        const touch = await page.evaluate(() => {
          const controls = [...document.querySelectorAll('[data-lf-page="machine"] button, [data-lf-page="machine"] input[type="search"]')];
          return controls.map((el) => {
            const r = el.getBoundingClientRect();
            const cs = getComputedStyle(el);
            return { label: (el.textContent ?? el.getAttribute('aria-label') ?? '').trim().slice(0, 24), w: Math.round(r.width), h: Math.round(r.height), minH: cs.minHeight, display: cs.display, cls: el.className, visible: r.width > 0 && r.height > 0 };
          }).filter((row) => row.visible);
        });
        const tooShort = touch.filter((row) => row.h < 39.5 || row.w < 39.5);
        assertEqual(tooShort.length, 0, `every visible 工具 control is a 40px touch target at 390: ${JSON.stringify(tooShort.slice(0, 8))}`);
        evidence.touchTools = { controls: touch.length, minHeight: Math.min(...touch.map((row) => row.h)) };
      }
    }
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(250);

    // ── 本机 · 机器: four status cards, app/update, facts, network, processes, recent ops ─────
    await page.locator('[data-lf-page-tab="machine"]').click();
    await page.locator('[data-lf-machine-system]').waitFor({ state: 'visible' });
    await waitFor(async () => await page.locator('[data-lf-process-row="5102"]').isVisible(), { label: 'process rows' });
    await waitFor(async () => await page.locator('[data-lf-fact-value="dataDir"]').isVisible(), { label: 'host facts with data dir' });
    await waitFor(async () => await page.locator('[data-lf-network-card="true"]').isVisible(), { label: 'network card' });
    await waitFor(async () => (await page.locator('[data-lf-recent-op]').count()) === 5, { label: 'recent operations list' });
    assertEqual(await page.locator('[data-lf-page-tab="machine"]').getAttribute('aria-selected'), 'true', 'machine tab selected');
    assertEqual(await page.locator('[data-lf-page-tab="tools"]').getAttribute('aria-selected'), 'false', 'tools tab released');
    const systemPageText = await page.locator('[data-lf-page="machine"]').innerText();
    for (const needle of ['应用与更新', '机器事实', '后台进程', '网络与可达性', '最近操作', 'DESKTOP-9VH92BJ', 'Ubuntu', 'summrise-device', '重启应用', '数据目录', '/home/operator/.local/share/summrise', '检查更新']) assert(systemPageText.includes(needle), `本机 · 机器 text ${JSON.stringify(needle)}`);
    assertEqual(await page.locator('[data-lf-system-stat]').count(), 4, 'four real status cards');
    const statText = (key) => page.locator(`[data-lf-system-stat="${key}"]`).innerText();
    const serviceStat = await statText('service');
    for (const needle of ['运行中', 'Summrise v2.2.8', '已运行']) assert(serviceStat.includes(needle), `service stat ${JSON.stringify(needle)}: ${serviceStat}`);
    const updateStat = await statText('update');
    for (const needle of ['已是最新', '当前版本 v2.2.8']) assert(updateStat.includes(needle), `update stat ${JSON.stringify(needle)}: ${updateStat}`);
    const hostStat = await statText('host');
    for (const needle of ['DESKTOP-9VH92BJ', '6 核']) assert(hostStat.includes(needle), `host stat ${JSON.stringify(needle)}: ${hostStat}`);
    const groupStat = await statText('group');
    for (const needle of ['已连接 home', '2 / 3']) assert(groupStat.includes(needle), `group stat ${JSON.stringify(needle)}: ${groupStat}`);
    assertEqual(await page.locator('[data-lf-app-version="true"]').innerText(), '2.2.8', 'app version is the running release');
    assertEqual(await page.locator('[data-lf-update-status="true"]').innerText(), '已是最新', 'update status from the real check record');
    assertEqual(await page.locator('[data-lf-update-kind="up-to-date"]').count(), 1, 'update kind up-to-date');
    assert((await page.locator('[data-lf-app-last-check="true"]').innerText()).match(/\d{2}:\d{2}/) !== null, 'last check shows a real clock time');
    assert((await page.locator('[data-lf-app-last-check="true"]').innerText()).includes('定时或手动'), 'last check names the real schedule trigger');
    assert((await page.locator('[data-lf-update-detail="true"]').innerText()).includes('没有报告待应用的更新'), 'update detail explains the latest check');
    assert((await page.locator('[data-lf-machine-restart-hint="true"]').innerText()).includes('重启会中断'), 'restart hint states the consequence');
    assertEqual(await page.locator('[data-lf-system-access="true"]').count(), 1, 'one Access cross-link');
    assertEqual(await page.locator('[data-lf-system-group="true"]').count(), 1, 'one group cross-link');
    assert(!(await page.locator('[data-lf-machine-system]').innerText()).includes('返回 AI 工作台'), 'no duplicate back-to-workbench body button');
    const fact = async (key) => await page.locator(`[data-lf-fact-value="${key}"]`).innerText();
    assertEqual(await fact('hostname'), 'DESKTOP-9VH92BJ', 'fact hostname');
    assert((await fact('system')).includes('Ubuntu'), 'fact system');
    assertEqual(await fact('dataDir'), '/home/operator/.local/share/summrise', 'fact data directory');
    assertEqual(await fact('pageOrigin'), fixture.base, 'fact page address');
    assertEqual(await page.locator('[data-lf-process-protected="4242"]').count(), 1, 'service process is protected');
    assertEqual(await page.locator('[data-lf-process-kill="4242"]').count(), 0, 'no kill control for the service');
    assertEqual(await page.locator('[data-lf-process-kill="5102"]').count(), 1, 'kill control for a user process');
    assertEqual(await page.locator('[data-lf-network-page-url="true"]').innerText(), `${fixture.base}/`, 'network card shows the real page origin');
    assert((await page.locator('[data-lf-network-mcp-url="true"]').innerText()).endsWith('/mcp'), 'network card shows the real MCP endpoint');
    assertEqual(await page.locator('[data-lf-network-group-name="true"]').innerText(), 'home', 'network card names the group');
    assertEqual(await page.locator('[data-lf-network-group-meta="true"]').innerText(), '2 / 3 台机器在线', 'network card shows 2 of 3 online');
    assert((await page.locator('[data-lf-network-footnote="true"]').innerText()).includes('群组延迟未报告'), 'network footnote never invents a group latency');
    assert((await page.locator('[data-lf-network-footnote="true"]').innerText()).includes('最近一次读取'), 'network footnote labels the initial read');
    const recentKinds = await page.locator('[data-lf-recent-op]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-recent-op')));
    assertEqual(recentKinds.join(','), 'update-check,approval-decided,operator-resumed,operator-paused,profile-updated', 'recent operations map the real newest rows only');
    const recentText = await page.locator('[data-lf-recent-card="true"]').innerText();
    for (const needle of ['检查了更新', 'terminal.write', '暂停了全部', '恢复了全部', '工具集']) assert(recentText.includes(needle), `recent operations text ${JSON.stringify(needle)}: ${recentText.slice(0, 400)}`);
    assert(!recentText.includes('txn'), 'recent operations never show txn.');
    assert((await page.locator('[data-lf-recent-time]').first().innerText()).match(/^\d{2}:\d{2}$/) !== null, 'recent operation shows a clock time');

    // 网络测试 re-reads panel + group fleet and marks the footnote as a test.
    const panelCallsBeforeTest = await count(state, 'GET', '/api/panel');
    await page.locator('[data-lf-network-test="true"]').click();
    await waitFor(async () => (await page.locator('[data-lf-network-footnote="true"]').innerText()).includes('最近一次测试'), { label: 'network test footnote' });
    assert(await count(state, 'GET', '/api/panel') > panelCallsBeforeTest, 'network test re-reads the panel');

    // Log dialog: bounded rows, Esc closes the dialog only (never pauses the running task), focus returns.
    const pausePostsBeforeLog = state.requests.filter((r) => r.method === 'POST' && r.path.startsWith('/api/local/operator/pause')).length;
    const logTrigger = page.locator('[data-lf-recent-logs="true"]');
    await logTrigger.click();
    await page.locator('[data-lf-log-dialog="true"]').waitFor({ state: 'visible' });
    assert((await page.locator('[data-lf-log-row]').count()) >= 4, 'log dialog lists the bounded event rows');
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-log-dialog="true"]').count()) === 0, { label: 'Esc closes the log dialog' });
    await waitFor(async () => (await page.evaluate(() => document.activeElement?.getAttribute('data-lf-recent-logs'))) === 'true', { label: 'log dialog returns focus to its trigger' });
    assertEqual(state.requests.filter((r) => r.method === 'POST' && r.path.startsWith('/api/local/operator/pause')).length, pausePostsBeforeLog, 'Esc in the log dialog never pauses the task');

    // 检查更新: one POST, bounded poll, recorded check, no unlock of a running task.
    const checkBeforeUpdate = await page.locator('[data-lf-app-last-check="true"]').innerText();
    const updatePostsBefore = state.updateRequests;
    await page.locator('[data-lf-update-check="true"]').click();
    await waitFor(() => state.updateRequests === updatePostsBefore + 1, { label: 'one update check POST', timeoutMs: 8000 });
    await waitFor(async () => (await page.locator('[data-lf-update-result="recorded"]').count()) === 1, { label: 'update check recorded', timeoutMs: 20000 });
    await waitFor(async () => (await page.locator('[data-lf-update-kind="up-to-date"]').count()) > 0, { label: 'checked state settles to up-to-date', timeoutMs: 8000 });
    assert((await page.locator('[data-lf-update-note="true"]').innerText()).includes('本机已记录这次更新检查'), 'update check notice names the recorded check');
    const checkAfterUpdate = await page.locator('[data-lf-app-last-check="true"]').innerText();
    assert(checkAfterUpdate !== checkBeforeUpdate, `last check moves to the new record: before ${JSON.stringify(checkBeforeUpdate)}, after ${JSON.stringify(checkAfterUpdate)}`);
    assert(/\d{2}:\d{2}/.test(checkAfterUpdate), `last check shows a clock time: ${JSON.stringify(checkAfterUpdate)}`);

    // Process kill: inline confirm, real call, refreshed list.
    await page.locator('[data-lf-process-kill="5102"]').click();
    await page.locator('[data-lf-process-confirm="5102"]').waitFor({ state: 'visible' });
    assert((await page.locator('[data-lf-process-confirm="5102"]').innerText()).includes('node'), 'kill confirm names the process');
    await page.locator('[data-lf-process-confirm-button="5102"]').click();
    await waitFor(async () => (await page.locator('[data-lf-process-notice="true"]').innerText()).includes('已结束 node'), { label: 'kill notice' });
    await waitFor(async () => (await page.locator('[data-lf-process-row="5102"]').count()) === 0, { label: 'killed process disappears' });
    assert(state.killedPids.has(5102), 'system.process_kill called for 5102');
    assertEqual(await page.locator('[data-lf-process-row="5377"]').count(), 1, 'other processes remain listed');

    // Restart: warning, cancel does not call host.restart.
    await page.locator('[data-lf-machine-restart]').click();
    await page.locator('[data-lf-machine-restart-panel]').waitFor({ state: 'visible' });
    assert((await page.locator('[data-lf-machine-restart-panel]').innerText()).includes('重启会中断'), 'restart confirmation states the consequence');
    await page.locator('[data-lf-machine-restart-cancel]').click();
    await waitFor(async () => (await page.locator('[data-lf-machine-restart-panel]').count()) === 0, { label: 'restart panel closes on cancel' });
    assertEqual(state.mcpBodies.filter((body) => body?.params?.name === 'host.restart').length, 0, 'cancel makes no host.restart call');

    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'machine-system-1600x896.png') });
    evidence.machinePages = { tools: 'files.list,terminal.write', plugins: 2, memory: { afterEditAddDelete: state.memory.length }, processes: 4, restartConfirm: true, updateCheck: 'recorded', recentOps: recentKinds, touchTools: evidence.touchTools };

    // 机器 page on narrow screens, plus 40px touch targets at 390.
    for (const [width, height, name] of [[1200, 800, 'machine-system-1200x800.png'], [760, 900, 'machine-system-760x900.png'], [390, 844, 'machine-system-390x844.png']]) {
      await page.setViewportSize({ width, height });
      await page.waitForTimeout(300);
      const overflow = await page.evaluate(() => ({ doc: document.documentElement.scrollWidth - window.innerWidth, body: document.body.scrollWidth - window.innerWidth }));
      assert(overflow.doc <= 1 && overflow.body <= 1, `no 机器 overflow at ${width}: ${JSON.stringify(overflow)}`);
      await page.screenshot({ path: path.join(evidenceDir, name) });
      if (width === 390) {
        const touch = await page.evaluate(() => {
          const controls = [...document.querySelectorAll('[data-lf-page="machine"] button, [data-lf-page="machine"] input[type="search"]')];
          return controls.map((el) => {
            const r = el.getBoundingClientRect();
            return { label: (el.textContent ?? el.getAttribute('aria-label') ?? '').trim().slice(0, 24), w: Math.round(r.width), h: Math.round(r.height), visible: r.width > 0 && r.height > 0 };
          }).filter((row) => row.visible);
        });
        const tooShort = touch.filter((row) => row.h < 39.5 || row.w < 39.5);
        assertEqual(tooShort.length, 0, `every visible 机器 control is a 40px touch target at 390: ${JSON.stringify(tooShort.slice(0, 8))}`);
        evidence.touchMachine = { controls: touch.length, minHeight: Math.min(...touch.map((row) => row.h)) };
      }
    }
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.waitForTimeout(200);

    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    assert(consoleErrors.filter((error) => !/favicon|404|409/i.test(error)).length === 0, `no console errors: ${consoleErrors.join(' | ')}`);
    const tools = [...new Set(state.mcpBodies.filter((body) => body?.method === 'tools/call').map((body) => body.params?.name))];
    evidence.tools = tools;
    evidence.consoleErrors = consoleErrors;
    evidence.drag = dragged.runs;
    await context.close();
    await fixture.close();

    // ── Local-only task: no observable window, honest empty stage, call actions + highlight ────
    const localState = createState({ joined: true });
    localState.layout = 'local-only';
    const lt = localState.at;
    localState.demo.title = '整理本机文件';
    localState.demo.plan = ['读取工作区文件', '查看最近运行'];
    localState.demo.sessions = [{ session_id: 'sess-files-1', kind: 'files', tool: 'files.list', state: 'open', started_at_ms: lt - 5000 }];
    localState.demo.calls = [
      { trace: 'tr-e1', task_id: 'task-demo', tool: 'files.list', plan_step: 0, title: '读取工作区文件', args_summary: 'workspace root', state: 'done', started_at_ms: lt - 5000, ended_at_ms: lt - 4800, ms: 200, session_id: 'sess-files-1' },
      { trace: 'tr-e2', task_id: 'task-demo', tool: 'runs.get', plan_step: 1, title: '查看最近运行', args_summary: 'run-layout-1', state: 'done', started_at_ms: lt - 4000, ended_at_ms: lt - 3900, ms: 100 }
    ];
    localState.demo.approval = { ...localState.demo.approval, state: 'approved' };
    const localFixture = await startFixture(localState, html);
    const second = await newPage(browser, localFixture.base, { onboarded: true, viewport: { width: 1600, height: 896 } });
    try {
      await goto(second.page, localFixture.base);
      await waitFor(async () => (await second.page.locator('[data-lf-desktop-idle="true"]').innerText()).includes('此任务没有可观察窗口'), { label: 'a local-only task shows an honest empty stage' });
      await second.page.evaluate(() => document.fonts.ready);
      await second.page.waitForTimeout(250);
      assertEqual(await second.page.locator('[data-lf-window]').count(), 0, 'no task window is fabricated for Files/Runs reads');
      assertEqual(await second.page.locator('[data-lf-window-tab]').count(), 0, 'no window strip for a task without observable windows');
      assertEqual(await second.page.locator('[data-lf-dock]').count(), 0, 'no Dock for a task without windows');
      assertEqual(await second.page.locator('[data-lf-current-call="true"]').count(), 1, 'the current local-only call is highlighted in the sidebar');
      assert((await second.page.locator('[data-lf-current-call="true"]').innerText()).includes('runs.get'), 'the highlighted row is the current runs.get call');
      assertEqual(await second.page.locator('[data-lf-step="0"] [data-lf-action="files"]').count(), 1, 'the files.list step offers local Files');
      assertEqual(await second.page.locator('[data-lf-step="1"] [data-lf-action="runs"]').count(), 1, 'the runs.get step offers local Runs');
      assertEqual(await second.page.locator('[data-lf-local-tools-open]').count(), 1, 'Local tools remains reachable with no task windows');
      const localTools = [...new Set(localState.mcpBodies.filter((body) => body?.method === 'tools/call').map((body) => body.params?.name))];
      assertEqual(localTools.length, 0, `no local tool call before the operator opens one: ${JSON.stringify(localTools)}`);
      await second.page.screenshot({ path: path.join(evidenceDir, 'layout-no-observable-1600x896.png') });
      await second.page.locator('[data-lf-step="0"] [data-lf-action="files"]').click();
      await waitFor(async () => (await second.page.locator('.d-local-tools-body .files-page').innerText()).includes('notes.txt'), { label: 'the local-only call action opens Files on this machine' });
      assertEqual(await second.page.locator('[data-lf-window]').count(), 0, 'opening local Files from the call action still opens no task window');
      await second.page.locator('[data-lf-local-tools-close]').click();
      await second.page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'detached' });
      assertEqual(second.external.length, 0, `no external requests in local-only leg: ${second.external.join(',')}`);
      assert(second.consoleErrors.filter((error) => !/favicon|404|409/i.test(error)).length === 0, `no console errors in local-only leg: ${second.consoleErrors.join(' | ')}`);
      evidence.localOnly = { idle: '此任务没有可观察窗口', tools: [...new Set(localState.mcpBodies.filter((body) => body?.method === 'tools/call').map((body) => body.params?.name))] };
    } catch (error) {
      console.error('LAYOUT LOCAL-ONLY DEBUG body:', (await second.page.locator('body').innerText().catch(() => '')).slice(0, 1200));
      await second.page.screenshot({ path: '/tmp/gate-layout-local-only-fail.png' }).catch(() => {});
      await second.context.close();
      await localFixture.close();
      throw error;
    }
    await second.context.close();
    await localFixture.close();
    return evidence;
  } catch (error) {
    console.error('LAYOUT DEBUG body:', (await page.locator('body').innerText().catch(() => '')).slice(0, 1200));
    console.error('LAYOUT DEBUG console:', consoleErrors.slice(0, 8).join(' | '));
    console.error('LAYOUT DEBUG reqs:', state.requests.slice(0, 24).map((r) => `${r.method} ${r.path} ${r.status}`).join(' | '));
    await page.screenshot({ path: '/tmp/gate-layout-fail.png' }).catch(() => {});
    await context.close();
    await fixture.close();
    throw error;
  }
}

// ── Access leg: D Chinese Access surface (clients/profile, policy CAS, token lifecycle) ────────
async function runAccessLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true });
  state.policyConflictOnce = true;
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, viewport: { width: 1600, height: 896 } });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-approval]').isVisible(), { label: 'pending approval' });
    await page.click('[data-lf-group-chip]');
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
    for (const needle of ['成员机器', '邀请与加入', '管理员共同确认', '恢复锚点 · 已配置', '离线机器仍保留在群组里', 'LAPTOP-7K2M4Q', 'DESKTOP-84T3LIN', '1 / 2', '已配置']) {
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
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, viewport: { width: 1600, height: 896 } });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-approval]').isVisible(), { label: 'local pending approval' });
    const remoteKey = OTHER_ID.slice(0, 12);
    await page.selectOption('[data-lf-machine-selector]', remoteKey);
    await waitFor(() => page.evaluate((key) => window.location.hash.includes(key), remoteKey), { label: 'remote machine route' });
    await waitFor(() => page.locator('[data-lf-task-chip]').isVisible(), { label: 'remote task selected from pushed summaries' });
    await waitFor(() => page.evaluate(() => { const img = document.querySelector('.obs-frame'); return img instanceof HTMLImageElement && img.complete && img.naturalWidth > 0; }), { label: 'remote browser observation frame' });
    await waitFor(() => page.locator('[data-lf-approval]').isVisible(), { label: 'remote approval card' });

    // Remote machine facts and read-only state are stated in words.
    const text = await page.locator('body').innerText();
    for (const needle of ['DESKTOP-84T3LIN', '巡检远程机器', '只读观察', '只读观察 · 浏览器会话', '只读观察 · 终端会话 #1', 'git status']) {
      assert(text.includes(needle), `remote read-only text ${JSON.stringify(needle)}`);
    }
    assert((await page.locator('[data-lf-live-chip]').innerText()).includes('只读观察'), 'topbar live chip says 只读观察');
    assert((await page.locator('[data-lf-stage-sub]').innerText()).includes('只读观察'), 'stage sub says 只读观察');
    assert((await page.locator('[data-lf-task-chip]').innerText()).includes('巡检远程机器'), 'task chip names remote task');
    assert((await page.locator('[data-lf-machine-text]').innerText()).includes('DESKTOP-84T3LIN'), 'machine breadcrumb names remote machine');
    assert((await page.locator('[data-lf-ops]').innerText()).includes('只读观察'), 'ops sidebar says 只读观察');
    assertEqual(await page.locator('[data-lf-window="browser"]').getAttribute('data-lf-readonly'), 'true', 'remote browser window is read-only');
    assertEqual(await page.locator('[data-lf-window="terminal"]').getAttribute('data-lf-readonly'), 'true', 'remote terminal window is read-only');

    // No pause/takeover/handback/end/decision controls on a remote page.
    assertEqual(await page.locator('[data-lf-pause]').count(), 0, 'no pause control for remote');
    assertEqual(await page.locator('[data-lf-takeover]').count(), 0, 'no takeover control for remote');
    assertEqual(await page.locator('[data-lf-handback]').count(), 0, 'no handback control for remote');
    assertEqual(await page.locator('[data-lf-end-task]').count(), 0, 'no end control for remote');
    assert(await page.locator('[data-lf-remote-readonly-hint]').isVisible(), 'read-only hint shown');
    assert((await page.locator('[data-lf-remote-readonly-hint]').innerText()).includes('目标机器的本机页面'), 'hint names the target machine page');
    assertEqual(await page.locator('[data-lf-approval-actionable="false"]').count(), 1, 'remote approval is not actionable');
    assertEqual(await page.locator('[data-lf-approval-allow]').count(), 0, 'no allow button for remote approval');
    assertEqual(await page.locator('[data-lf-approval-deny]').count(), 0, 'no deny button for remote approval');
    assert((await page.locator('[data-lf-approval-blocked="remote"]').innerText()).includes('只读 · 在目标机器本机页面确认'), 'remote approval blocked note');

    // Streams: discovery + task over the group observe route; no polling, no group/tasks read on
    // the happy path (pushed summaries), no local observe read for a remote task.
    assertEqual(await count(state, 'GET', '/api/group/observe'), 2, 'group observe stream: one discovery + one task');
    assertEqual(await count(state, 'GET', '/api/group/tasks'), 0, 'pushed discovery needs no bounded tasks read');
    assertEqual(await count(state, 'GET', '/api/local/observe'), 1, 'local observe closed after switching to the remote machine');
    assertEqual(await count(state, 'GET', '/api/local/tasks'), 1, 'local tasks list read once at boot');
    assertEqual(await count(state, 'GET', '/events'), 1, 'one /events stream');
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(250);
    await page.screenshot({ path: path.join(evidenceDir, 'remote-readonly-1600x896.png') });
    const idleAt = state.requests.length;
    await page.waitForTimeout(1300);
    assertEqual(state.requests.length, idleAt, 'no requests while watching a remote task');
    assertEqual(state.cookies.length, 0, 'no cookies');
    assertEqual(external.length, 0, `no external requests: ${external.join(',')}`);
    assertEqual(consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors: ${consoleErrors.slice(0, 5).join(' | ')}`);
    evidence.remote = { machine: 'DESKTOP-84T3LIN', task: 'task-remote-1', observeStreams: 2, groupTasksReads: 0, requests: state.requests.length };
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
    assert(remotePageText.includes('只读') && remotePageText.includes('DESKTOP-84T3LIN'), 'remote page explains the read-only boundary');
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
  const state = createState({ joined: false });
  const fixture = await startFixture(state, html);
  const first = await newPage(browser, fixture.base, { onboarded: false, locale: null });
  try {
    await goto(first.page, fixture.base);
    await waitFor(() => first.page.locator('[data-lf-onboarding]').isVisible(), { label: 'onboarding (default English)' });
    const onboarding = await first.page.locator('body').innerText();
    for (const choice of ['Use this machine only', 'Create a group', 'Join a group']) assert(onboarding.includes(choice), `English onboarding choice ${choice}`);
    assert(!/[\u4e00-\u9fff]/.test(onboarding.replace(/中文/g, '')), `default onboarding must be English (only the 中文 switch is Chinese): ${onboarding.slice(0, 400)}`);
    await first.page.screenshot({ path: path.join(evidenceDir, 'en-onboarding-1600x896.png') });
    await first.page.getByRole('button', { name: /Use this machine only/ }).click();
    await waitFor(() => first.page.locator('[data-lf-desktop-idle="true"]').isVisible(), { label: 'idle desktop (English)' });
    const idle = await first.page.locator('body').innerText();
    for (const needle of ['No AI task', 'Waiting for AI operations', 'View access']) assert(idle.includes(needle), `English idle copy ${needle}`);
    assert(!/[\u4e00-\u9fff]/.test(idle.replace(/中文/g, '')), `default idle desktop must be English (only the 中文 switch is Chinese): ${idle.slice(0, 400)}`);
    assertEqual(await first.page.locator('[data-lf-locale="en"]').getAttribute('aria-pressed'), 'true', 'EN is the default active switch');
    await first.page.screenshot({ path: path.join(evidenceDir, 'en-idle-desktop-1600x896.png') });
    // Switch to Chinese immediately; it persists across reload.
    await first.page.locator('[data-lf-locale="zh"]').click();
    await waitFor(() => first.page.locator('[data-lf-desktop-idle="true"]').innerText().then((t) => t.includes('等待 AI 操作')), { label: 'Chinese idle after switch' });
    assert((await first.page.locator('body').innerText()).includes('当前没有 AI 任务'), 'Chinese empty state after switch');
    assertEqual(await first.page.locator('[data-lf-locale="zh"]').getAttribute('aria-pressed'), 'true', 'Chinese switch reflected');
    await first.page.reload({ waitUntil: 'domcontentloaded' });
    await first.page.waitForSelector('[data-lf-shell]', { timeout: 15000 });
    await waitFor(() => first.page.locator('[data-lf-desktop-idle="true"]').innerText().then((t) => t.includes('等待 AI 操作')), { label: 'Chinese persists after reload' });
    // Back to English; it persists too.
    await first.page.locator('[data-lf-locale="en"]').click();
    await waitFor(() => first.page.locator('[data-lf-desktop-idle="true"]').innerText().then((t) => t.includes('Waiting for AI operations')), { label: 'English idle after switch back' });
    await first.page.reload({ waitUntil: 'domcontentloaded' });
    await first.page.waitForSelector('[data-lf-shell]', { timeout: 15000 });
    await waitFor(() => first.page.locator('[data-lf-desktop-idle="true"]').innerText().then((t) => t.includes('Waiting for AI operations')), { label: 'English persists after reload' });
    assertEqual(first.consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in English idle: ${first.consoleErrors.join(' | ')}`);
    evidence.enIdle = { choices: 3, defaultEnglish: true, switchedZh: true, persistedReloads: true };
  } catch (error) {
    console.error('EN DEBUG body:', (await first.page.locator('body').innerText().catch(() => '')).slice(0, 1200));
    throw error;
  } finally {
    await first.context.close();
    await fixture.close();
  }

  const state2 = createState({ joined: true });
  state2.enTools = true;
  const fixture2 = await startFixture(state2, html);
  const second = await newPage(browser, fixture2.base, { onboarded: true, locale: null });
  try {
    await goto(second.page, fixture2.base);
    await waitFor(() => second.page.locator('[data-lf-approval]').isVisible(), { label: 'English workbench approval card' });
    await waitFor(async () => second.page.evaluate(() => { const img = document.querySelector('.obs-frame'); return img instanceof HTMLImageElement && img.complete && img.naturalWidth > 0; }), { label: 'English browser observation frame' });
    await second.page.waitForTimeout(200);
    const body = await second.page.locator('body').innerText();
    for (const needle of ['AI is working', 'Operation display', 'Allow once', 'Deny', 'Take over', 'End task', 'Read-only observation', 'Awaiting approval']) {
      assert(body.includes(needle), `English workbench copy ${needle}`);
    }
    for (const zh of ['AI 正在操作', '操作显示', '允许一次', '拒绝', '接手操作', '结束任务', '窗口总览', '处理记录', '查看接入方式', '当前没有 AI 任务', '等待确认', '只读观察']) {
      assert(!body.includes(zh), `default English workbench must not show Chinese chrome ${JSON.stringify(zh)}`);
    }
    await second.page.screenshot({ path: path.join(evidenceDir, 'en-ai-workbench-1600x896.png') });
    // Switch to Chinese and back: the same live workbench re-renders both ways.
    await second.page.locator('[data-lf-locale="zh"]').click();
    await waitFor(() => second.page.locator('[data-lf-window="browser"]').innerText().then((t) => t.includes('浏览器会话')), { label: 'Chinese workbench after switch' });
    assert((await second.page.locator('body').innerText()).includes('允许一次'), 'Chinese workbench copy after switch');
    await second.page.locator('[data-lf-locale="en"]').click();
    await waitFor(() => second.page.locator('[data-lf-window="browser"]').innerText().then((t) => t.includes('Browser session')), { label: 'English workbench after switch back' });
    // English Mission Control lists the same real windows only.
    await second.page.keyboard.press('Alt+m');
    await waitFor(() => second.page.locator('[data-lf-mission="true"]').isVisible(), { label: 'English Mission Control opens' });
    const mc = await second.page.locator('[data-lf-mission="true"]').innerText();
    for (const needle of ['Window overview', 'Browser session', 'Terminal session #1', 'Windows come from real operations']) assert(mc.includes(needle), `English Mission Control ${needle}`);
    assertEqual(await second.page.locator('[data-lf-mission-card]').count(), 2, 'English Mission Control shows two real windows');
    await second.page.screenshot({ path: path.join(evidenceDir, 'en-ai-mission-1600x896.png') });
    await second.page.keyboard.press('Escape');
    assertEqual(second.consoleErrors.filter((e) => !/favicon|404/i.test(e)).length, 0, `no console errors in English workbench: ${second.consoleErrors.join(' | ')}`);
    evidence.enWorkbench = { defaultEnglish: true, togglesBothWays: true, missionCards: 2 };
    // 2.2.8: the same English session visits the new machine, group, Access and drawer surfaces.
    // Chrome must stay English; technical nouns and real data keep their own spelling.
    const noZh = (label, text, dataAllow = []) => {
      let cleaned = text;
      for (const allow of dataAllow) cleaned = cleaned.split(allow).join('');
      const leak = cleaned.match(/[\u4e00-\u9fff]+/g);
      assert(leak === null, `${label} has no Chinese chrome: ${leak?.slice(0, 8).join(', ')} in ${text.slice(0, 300)}`);
    };

    await second.page.locator('[data-lf-local-tools-open]').click();
    await second.page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'visible' });
    const drawerText = await second.page.locator('[data-lf-local-tools="true"]').innerText();
    for (const needle of ['Local tools', 'Terminal', 'Files', 'Runs', 'Screen', 'Esc']) assert(drawerText.includes(needle), `English drawer ${JSON.stringify(needle)}: ${drawerText.slice(0, 240)}`);
    noZh('English drawer', drawerText);
    await second.page.locator('[data-lf-local-tools-close]').click();
    await second.page.locator('[data-lf-local-tools="true"]').waitFor({ state: 'detached' });

    await second.page.locator('[data-lf-rail-btn="machine"]').click();
    await second.page.locator('[data-lf-page="machine"]').waitFor({ state: 'visible' });
    await waitFor(async () => await second.page.locator('[data-lf-tool-row="files.list"]').isVisible(), { label: 'English 本机 tools' });
    await waitFor(async () => await second.page.locator('[data-lf-memory-row="mem-1"]').isVisible(), { label: 'English memory rows' });
    const enTools = await second.page.locator('[data-lf-page="machine"]').innerText();
    for (const needle of ['Tool catalogue', 'Installed plugins', 'Memory', 'core ships 38 by default', 'Need to run a command or look at files?', 'Git tools', 'Workspace conventions']) assert(enTools.includes(needle), `English 工具 ${JSON.stringify(needle)}`);
    noZh('English 本机 · 工具', enTools);
    await second.page.locator('[data-lf-page-tab="machine"]').click();
    await second.page.locator('[data-lf-machine-system]').waitFor({ state: 'visible' });
    await waitFor(async () => await second.page.locator('[data-lf-process-row="5102"]').isVisible(), { label: 'English machine processes' });
    await waitFor(async () => await second.page.locator('[data-lf-network-card="true"]').isVisible(), { label: 'English network card' });
    await waitFor(async () => (await second.page.locator('[data-lf-recent-op]').count()) === 5, { label: 'English recent operations' });
    const enMachine = await second.page.locator('[data-lf-page="machine"]').innerText();
    for (const needle of ['Service status', 'Up to date', 'App & updates', 'Machine facts', 'Background processes', 'Network & reachability', 'Recent operations', 'Check for updates', 'Restart app', 'Data directory', 'Page address', 'remote machine']) assert(enMachine.includes(needle) || needle === 'remote machine', `English 机器 ${JSON.stringify(needle)}`);
    noZh('English 本机 · 机器', enMachine);

    await second.page.locator('[data-lf-rail-btn="group"]').click();
    await second.page.locator('[data-lf-page="group"]').waitFor({ state: 'visible' });
    await waitFor(async () => await second.page.locator('[data-lf-group-overview]').isVisible(), { label: 'English group overview' });
    await waitFor(async () => (await second.page.locator('[data-lf-group-stat]').count()) === 4, { label: 'English overview stats' });
    // The pending-changes read resolves independently of the group stats: wait for its row
    // before reading the overview text, or a loaded CI machine sees "Reading pending changes…"
    // where the pending title assertion expects the proposal.
    await waitFor(async () => (await second.page.locator('[data-lf-group-pending-item]').count()) >= 1, { label: 'English overview pending change row' });
    const enOverview = await second.page.locator('[data-lf-page="group"]').innerText();
    for (const needle of ['Overview', 'Machines', 'Activity', 'Online machines', 'My role', 'Pending changes', 'Recovery anchor', 'Member machines', 'Recent activity', 'Group information', 'Review & confirm', 'Promote LAPTOP-7K2M4Q to admin', 'This machine', 'Offline']) assert(enOverview.includes(needle), `English overview ${JSON.stringify(needle)}: ${enOverview.slice(0, 400)}`);
    noZh('English group overview', enOverview);
    await second.page.locator('[data-lf-page-tab="machines"]').click();
    await waitFor(async () => await second.page.locator('[data-lf-group-invite-link]').isVisible(), { label: 'English invite link' });
    const enMachines = await second.page.locator('[data-lf-page="group"]').innerText();
    for (const needle of ['Invites & joining', 'Invite link', 'Copy invite', 'Admin co-signing', 'Recovery anchor', 'Group management', 'LAPTOP-7K2M4Q', 'DESKTOP-84T3LIN']) assert(enMachines.includes(needle), `English machines ${JSON.stringify(needle)}`);
    noZh('English group machines', enMachines);
    await second.page.locator('[data-lf-page-tab="activity"]').click();
    await waitFor(async () => (await second.page.locator('[data-lf-group-activity-row]').count()) === 6, { label: 'English activity rows' });
    const enActivity = await second.page.locator('[data-lf-page="group"]').innerText();
    for (const needle of ['Group activity', 'How to read this activity', 'Machine availability', 'All', 'Tasks', 'Group', 'Access', 'Called terminal.write', 'Succeeded', 'Denied', 'Failed', 'from DESKTOP-9VH92BJ', 'AI client']) assert(enActivity.includes(needle), `English activity ${JSON.stringify(needle)}: ${enActivity.slice(0, 400)}`);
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
  } catch (error) {
    console.error('EN DEBUG body:', (await second.page.locator('body').innerText().catch(() => '')).slice(0, 1600));
    throw error;
  } finally {
    await second.context.close();
    await fixture2.close();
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
const LEGS = ['local', 'ai', 'layout', 'access', 'remote', 'en'];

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
        const evidence = leg === 'local' ? await runLocalLeg(browser, html, evidenceDir) : leg === 'ai' ? await runAiLeg(browser, html, evidenceDir, args.shots) : leg === 'layout' ? await runLayoutLeg(browser, html, evidenceDir) : leg === 'access' ? await runAccessLeg(browser, html, evidenceDir) : leg === 'en' ? await runEnLeg(browser, html, evidenceDir) : await runRemoteLeg(browser, html, evidenceDir);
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
