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
// Legs: local, home (task thread, clickable other-running jump, clear-test-tasks), states (failure,
// history + single-other status, disconnect+reconnect, idle), layout (1878/1600/1280/1200/980/
// 860/760/560/390), access, update, devices (remote read-only group machine), en (explicit English,
// 中/EN switch, EN pages).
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
const CLEAR_ENDED_ID = 'task-release-probe';
const CLEAR_RUNNING_ID = 'task-release-live';
const REAL_ENDED_ID = 'task-real-ended';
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
    removedTasks: new Set(),
    clearBodies: [],
    lastClearResponse: null,
    filesWrites: [],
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
      // Real backend: `connected` is a live /mcp session. The empty first-run scenario has none;
      // the install row appears only once the connect flow hands out a code (the POST below).
      { client_key: 'install', credential: { kind: 'install_token', id: 'install' }, label: 'DeepSeek Harness 0.4.0', client: { name: 'DeepSeek Harness', version: '0.4.0' }, connected: scenario !== 'empty', tools_profile: 'core', last_seen_ms: t - 2000, recent_task: { task_id: MAIN_ID, title: MAIN_TITLE, state: 'running' } },
      { client_key: 'token:tok1', credential: { kind: 'fleet_token', id: 'tok1' }, label: 'laptop-agent', client: null, connected: false, tools_profile: 'full', last_seen_ms: null, recent_task: null }
    ],
    tokens: [
      { id: 'tok1', name: 'laptop-agent', kind: 'fleet', device_ids: [DEVICE_ID, OTHER_ID], allow_destructive: true, created_ms: t - 90_000, expires_ms: null, revoked: false }
    ],
    tokenSeq: 1,
    installToken: 'install-token-gate-secret',
    installRotations: 0,
    // 2.2.8 machine pages: real memory store shape + panel/update events.
    memory: [
      { id: 'mem-1', text: 'Workspace conventions: use pnpm for page builds and keep commits in English.', tags: ['workspace', 'conventions'] },
      { id: 'mem-2', text: 'Release checklist: run gate:local and capture evidence before tagging.', tags: ['release'] }
    ],
    memorySeq: 2,
    // 2.2.22 operation records: one reusable AI procedure with a repro, one whose last loop failed,
    // one deleted record in the recycle bin, and one loop still running on the first record.
    records: [
      {
        id: 'rec-gate-1', revision: 2, title: '修复 checkout 布局并验证跳转',
        scenario: '结算页栅格错位或提交后没有跳到成功页时，用这套步骤复现、修复并验证。',
        steps: ['打开 checkout 页面并记录错位区块', '修复栅格与订单摘要布局', '运行 npm test -- --run', '验证提交后跳到 /checkout/success'],
        verification: '结账流程端到端通过，提交后 URL 为 /checkout/success。',
        notes: '先确认本地服务已启动；截图不要写入档案。',
        tags: ['checkout', 'e2e'],
        repro: {
          workspace_root: '/home/operator/project',
          actions: [{ tool: 'runs.exec', arguments: { command: 'npm test -- --run', cwd: '/home/operator/project' }, expect: { exit_code: 0 } }]
        },
        created_at_ms: t - 360_000, updated_at_ms: t - 120_000, machine_id: DEVICE_ID, task_id: MAIN_ID,
        run_ids: ['run-1'], source: 'ai', author: { kind: 'ai', name: 'DeepSeek Harness' },
        updated_by: { kind: 'operator', name: 'operator' }, client: { name: 'DeepSeek Harness', version: '0.4.0' },
        use_count: 3, last_used_at_ms: t - 180_000, redacted: false, deleted: false
      },
      {
        id: 'rec-gate-2', revision: 1, title: '整理发布清单',
        scenario: '准备 canary 发布时，按顺序核对版本号、标记和安装器资产。',
        steps: ['确认 main 的 CI 全绿', '更新 page markers 版本', '打 tag 并等待安装器 CI'],
        verification: 'verify-release 输出 PASS 且资产数为 22。',
        notes: '安装器 CI 运行期间不要推送 main。',
        tags: ['release'], created_at_ms: t - 900_000, updated_at_ms: t - 300_000, machine_id: DEVICE_ID, task_id: AUTO_ID,
        run_ids: [], source: 'ai', author: { kind: 'ai', name: 'DeepSeek Harness' },
        updated_by: { kind: 'ai', name: 'DeepSeek Harness' }, client: { name: 'DeepSeek Harness', version: '0.4.0' },
        use_count: 1, last_used_at_ms: null, redacted: false, deleted: false
      },
      {
        id: 'rec-gate-trash', revision: 3, title: '旧的临时排查记录',
        scenario: '已过时的临时排查步骤。', steps: ['检查旧日志'], verification: '', notes: '', tags: ['temp'],
        created_at_ms: t - 1_200_000, updated_at_ms: t - 600_000, machine_id: DEVICE_ID, task_id: null,
        run_ids: [], source: 'ai', author: { kind: 'ai', name: 'DeepSeek Harness' },
        updated_by: { kind: 'ai', name: 'DeepSeek Harness' }, client: { name: 'DeepSeek Harness', version: '0.4.0' },
        use_count: 0, last_used_at_ms: null, redacted: false, deleted: true
      }
    ],
    recordsSeq: 3,
    loops: [
      {
        loop_id: 'loop-gate-run', record_id: 'rec-gate-1', record_title: '修复 checkout 布局并验证跳转', record_revision: 2,
        state: 'running', iterations: 5, iteration: 2, current_iteration: 2, completed_iterations: 1, failures: 0,
        failed_iteration: null, last_error: null, started_at_ms: t - 60_000, ended_at_ms: null, stop_reason: null,
        interval_ms: 0, stop_on_failure: true, max_duration_ms: 1_800_000, actions_hash: '5c1e9a7b', actions_count: 1,
        started_by: { kind: 'ai', name: 'DeepSeek Harness' }, task_id: MAIN_ID,
        iterations_log: [
          { iteration: 1, started_at_ms: t - 60_000, duration_ms: 920, ok: true, actions: [{ tool: 'runs.exec', outcome: 'ok', exit_code: 0, run_id: 'run-1', error: null }], failure_preview: null }
        ]
      },
      {
        loop_id: 'loop-gate-failed', record_id: 'rec-gate-2', record_title: '整理发布清单', record_revision: 1,
        state: 'failed', iterations: 3, iteration: 2, current_iteration: 2, completed_iterations: 2, failures: 1,
        failed_iteration: 2, last_error: 'runs.exec exited 1', started_at_ms: t - 300_000, ended_at_ms: t - 240_000, stop_reason: 'failed',
        interval_ms: 0, stop_on_failure: true, max_duration_ms: 1_800_000, actions_hash: '9b7c2e41', actions_count: 1,
        started_by: { kind: 'ai', name: 'DeepSeek Harness' }, task_id: AUTO_ID,
        failure_preview: 'Error: expected URL /checkout/success, got /checkout?step=payment',
        iterations_log: [
          { iteration: 1, started_at_ms: t - 300_000, duration_ms: 800, ok: true, actions: [{ tool: 'runs.exec', outcome: 'ok', exit_code: 0, run_id: 'run-2', error: null }], failure_preview: null },
          { iteration: 2, started_at_ms: t - 260_000, duration_ms: 1400, ok: false, actions: [{ tool: 'runs.exec', outcome: 'failed', exit_code: 1, run_id: 'run-3', error: 'runs.exec exited 1' }], failure_preview: 'Error: expected URL /checkout/success, got /checkout?step=payment' }
        ]
      }
    ],
    recordsCalls: [],
    panelCheckAt: t - 120_000,
    panelCheckTrigger: 'schedule',
    pendingPanelCheckAt: null,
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

function recordsUsageOf(state) {
  const active = state.records.filter((record) => !record.deleted);
  const deleted = state.records.filter((record) => record.deleted);
  const bytes = (rows) => rows.reduce((sum, record) => sum + JSON.stringify(record).length, 0);
  return {
    active: active.length, active_max: 5000, active_bytes: bytes(active), active_max_bytes: 64 * 1024 * 1024,
    deleted: deleted.length, deleted_max: 200, deleted_bytes: bytes(deleted), deleted_max_bytes: 8 * 1024 * 1024,
    skipped_lines: 0, compaction_failures: 0, compaction_pending: false
  };
}

function recordEvidenceOf(state, recordId) {
  const finished = state.loops
    .filter((loop) => loop.record_id === recordId && loop.state !== 'running' && loop.state !== 'stopping')
    .sort((left, right) => (right.ended_at_ms ?? 0) - (left.ended_at_ms ?? 0));
  const active = state.loops.find((loop) => loop.record_id === recordId && (loop.state === 'running' || loop.state === 'stopping')) ?? null;
  const last = finished[0] ?? null;
  return {
    last_loop_state: last?.state ?? null,
    last_loop_at_ms: last?.ended_at_ms ?? null,
    last_loop: last === null ? null : {
      loop_id: last.loop_id, state: last.state, at_ms: last.ended_at_ms ?? last.started_at_ms,
      record_revision: last.record_revision, ...(last.failed_iteration !== null ? { failed_iteration: last.failed_iteration } : {})
    },
    active_loop: active === null ? null : {
      loop_id: active.loop_id, state: active.state, iteration: Math.max(active.current_iteration ?? 0, active.completed_iterations ?? 0),
      completed_iterations: active.completed_iterations, failures: active.failures, started_at_ms: active.started_at_ms,
      record_revision: active.record_revision
    }
  };
}

function recordSummaryOf(state, record) {
  const evidence = recordEvidenceOf(state, record.id);
  return {
    id: record.id, title: record.title, scenario_preview: record.scenario.slice(0, 160), tags: record.tags,
    revision: record.revision, source: record.source, author: record.author, use_count: record.use_count,
    last_used_at_ms: record.last_used_at_ms, updated_at_ms: record.updated_at_ms, task_id: record.task_id,
    machine_id: record.machine_id, deleted: record.deleted, redacted: record.redacted,
    has_repro: record.repro !== undefined && record.repro !== null,
    last_loop_state: evidence.last_loop_state, last_loop_at_ms: evidence.last_loop_at_ms
  };
}

function loopSummaryOf(loop) {
  const { iterations_log: log, ...header } = loop;
  return {
    ...header,
    ...(loop.state === 'running' ? { stop_requested: false } : {}),
    last_iteration: Array.isArray(log) && log.length > 0 ? log[log.length - 1] : null,
    failed_iteration_log: Array.isArray(log) ? log.find((entry) => entry.iteration === loop.failed_iteration) ?? null : null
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
      core: { tools: ['task.begin', 'task.update', 'task.end', 'task.status', 'task.list', 'browser.open', 'browser.navigate', 'browser.eval', 'browser.click', 'browser.type', 'browser.screenshot', 'browser.close', 'browser.list', 'terminal.create', 'terminal.write', 'terminal.read', 'terminal.resize', 'terminal.close', 'terminal.list', 'terminal.screen', 'terminal.goal', 'runs.exec', 'runs.status', 'runs.list', 'runs.get', 'files.read', 'files.write', 'files.mkdir', 'files.list', 'memory.append', 'memory.update', 'memory.delete', 'memory.search', 'memory.list', 'memory.export', 'records.save', 'records.update', 'records.delete', 'records.restore', 'records.get', 'records.search', 'records.list', 'loops.start', 'loops.status', 'loops.stop', 'loops.list', 'state.get', 'host.facts', 'screen.capture', 'txn.begin'] },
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
  // Bookkeeping lifecycle calls are recorded on the task but must never render as activity rows.
  for (const lifecycle of [
    { trace: 'tr-tb', tool: 'task.begin', title: 'Start task', at: start5 - 9_000 },
    { trace: 'tr-tu', tool: 'task.update', title: 'Update task', at: start5 - 8_800 },
    { trace: 'tr-ts', tool: 'task.status', title: 'Check task status', at: start5 - 8_700 },
    { trace: 'tr-tl', tool: 'task.list', title: 'List tasks', at: start5 - 8_600 }
  ]) {
    calls.push({ trace: lifecycle.trace, task_id: MAIN_ID, tool: lifecycle.tool, plan_step: 0, title: lifecycle.title, args_summary: '{}', state: 'done', started_at_ms: lifecycle.at, ended_at_ms: lifecycle.at + 50, ms: 50 });
  }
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

/**
 * An ended real operator task with lifecycle rows, a handback action and a runs.exec call. Its
 * title deliberately starts with `Release`: that word alone is not a probe marker, so the
 * clear-tests fixture proves a real `Release…` task survives while the probe client is what marks
 * the ended probe for removal.
 */
function realEndedTask(state) {
  const day = state.dayBase;
  const endedAt = day - 20_000;
  const started = day - 30_000;
  const calls = [
    { trace: 'tr-rb', task_id: REAL_ENDED_ID, tool: 'task.begin', plan_step: 0, title: 'Start task', args_summary: 'Release notes 2.2.22', state: 'done', started_at_ms: started, ended_at_ms: started + 100, ms: 100 },
    { trace: 'tr-rh', task_id: REAL_ENDED_ID, tool: 'task.handback', plan_step: 0, title: '交还任务', args_summary: 'all', state: 'done', started_at_ms: started + 500, ended_at_ms: started + 700, ms: 200 },
    { trace: 'tr-rx', task_id: REAL_ENDED_ID, tool: 'runs.exec', plan_step: 1, title: 'npm test', args_summary: commandArgs('npm', ['test']), state: 'done', started_at_ms: started + 1_000, ended_at_ms: started + 2_000, ms: 1_000, run_id: 'run-real-1', session_id: 'run:run-real-1' },
    { trace: 'tr-rf', task_id: REAL_ENDED_ID, tool: 'files.read', plan_step: 1, title: '读取 checkout 页面', args_summary: 'src/pages/checkout/index.tsx', state: 'done', started_at_ms: started + 2_500, ended_at_ms: started + 2_700, ms: 200 },
    { trace: 'tr-re', task_id: REAL_ENDED_ID, tool: 'task.end', plan_step: null, title: 'End task', args_summary: '{}', state: 'done', started_at_ms: endedAt - 100, ended_at_ms: endedAt, ms: 100 }
  ];
  const sessions = [{ session_id: 'run:run-real-1', kind: 'run', tool: 'runs.exec', state: 'closed', target: 'run-real-1', call: 'tr-rx', started_at_ms: started + 1_000 }];
  return {
    task_id: REAL_ENDED_ID, title: 'Release notes 2.2.22', state: 'completed', origin: 'api', plan: null,
    started_at_ms: started, updated_at_ms: endedAt, last_activity_ms: endedAt,
    ended_at_ms: endedAt, duration_ms: endedAt - started,
    paused: false, ai_detached: false, current_step: null,
    sessions, calls, client: { name: 'claude-code', version: '1.0' }
  };
}

/** A running release probe: counted by clear-tests as kept_running and never removed. */
function clearRunningProbeTask(state) {
  const now = state.now();
  const day = state.dayBase;
  const started = day - 6_000;
  const calls = [
    { trace: 'tr-lb', task_id: CLEAR_RUNNING_ID, tool: 'task.begin', plan_step: 0, title: 'Start task', args_summary: 'Release live probe 2.2.19', state: 'done', started_at_ms: started, ended_at_ms: started + 100, ms: 100 },
    { trace: 'tr-lp', task_id: CLEAR_RUNNING_ID, tool: 'runs.exec', plan_step: 0, title: 'npm run verify:release', args_summary: commandArgs('npm', ['run', 'verify:release']), state: 'running', started_at_ms: started + 200, run_id: 'run-live-1', session_id: 'run:run-live-1' }
  ];
  const sessions = [{ session_id: 'run:run-live-1', kind: 'run', tool: 'runs.exec', state: 'running', target: 'run-live-1', call: 'tr-lp', started_at_ms: started + 200 }];
  return {
    task_id: CLEAR_RUNNING_ID, title: 'Release live probe 2.2.19', state: 'running', origin: 'api', plan: null,
    started_at_ms: started, updated_at_ms: now - 30_000, last_activity_ms: now - 30_000,
    paused: false, ai_detached: false, current_step: null,
    sessions, calls, client: { name: 'Summrise Release Probe 2.2.19', version: '2.2.19' }
  };
}

/** An ended release probe that `clear-tests` removes (real records stay). */
function clearEndedProbeTask(state) {
  const day = state.dayBase;
  const endedAt = day - 5_000;
  const started = day - 8_000;
  const calls = [
    { trace: 'tr-cb', task_id: CLEAR_ENDED_ID, tool: 'task.begin', plan_step: 0, title: 'Start task', args_summary: 'Release probe 2.2.19', state: 'done', started_at_ms: started, ended_at_ms: started + 100, ms: 100 },
    { trace: 'tr-cp', task_id: CLEAR_ENDED_ID, tool: 'runs.exec', plan_step: 0, title: 'npm run verify:release', args_summary: commandArgs('npm', ['run', 'verify:release']), state: 'done', started_at_ms: started + 500, ended_at_ms: endedAt - 500, ms: endedAt - 500 - (started + 500), run_id: 'run-clear-1', session_id: 'run:run-clear-1' },
    { trace: 'tr-ce', task_id: CLEAR_ENDED_ID, tool: 'task.end', plan_step: null, title: 'End task', args_summary: '{}', state: 'done', started_at_ms: endedAt - 200, ended_at_ms: endedAt, ms: 200 }
  ];
  const sessions = [{ session_id: 'run:run-clear-1', kind: 'run', tool: 'runs.exec', state: 'closed', target: 'run-clear-1', call: 'tr-cp', started_at_ms: started + 500 }];
  return {
    task_id: CLEAR_ENDED_ID, title: 'Release probe 2.2.19', state: 'completed', origin: 'api', plan: null,
    started_at_ms: started, updated_at_ms: endedAt, last_activity_ms: endedAt,
    ended_at_ms: endedAt, duration_ms: endedAt - started,
    paused: false, ai_detached: false, current_step: null,
    sessions, calls, client: { name: 'Summrise Release Probe 2.2.19', version: '2.2.19' }
  };
}

/** The device's clear-tests predicate (mirrors device/device/src/mcp/operator.rs). */
function isTestTask(task) {
  if (task.origin !== 'api') return false;
  if (typeof task.client?.name === 'string' && task.client.name.startsWith('Summrise Release Probe')) return true;
  const title = String(task.title ?? '').trim();
  return title.startsWith('R-3 ') && title.toLowerCase().includes('probe');
}

function isEndedTask(task) {
  return task.state === 'completed' || task.state === 'aborted' || task.state === 'expired';
}

/** Full task documents for the current scenario (newest activity first). */
function tasksOf(state) {
  let list;
  switch (state.scenario) {
    case 'empty':
      list = [];
      break;
    case 'idle':
      list = [releaseTask(state), verifyTask(state), autoTask(state), demoTask(state)];
      break;
    case 'single':
    case 'failure':
      list = [demoTask(state)];
      break;
    case 'windows':
      // The browser task lets the live card show its picture and the single-kind panel state.
      list = [demoTask(state), verifyTask(state)];
      break;
    case 'history-other':
      list = [demoTask(state), realEndedTask(state)];
      break;
    case 'clear':
      list = [demoTask(state), clearRunningProbeTask(state), realEndedTask(state), clearEndedProbeTask(state)];
      break;
    default:
      list = [demoTask(state), autoTask(state), verifyTask(state), releaseTask(state)];
  }
  return list.filter((task) => !state.removedTasks.has(task.task_id));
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
/** End the main demo task once (used by the operator end route and the final-frame scenario). */
function endDemoTask(state, outcome = 'completed', reason = null) {
  const now = state.now();
  state.taskState['task-demo'] = outcome;
  state.paused['task-demo'] = false;
  emit(state, 'task.ended_by_operator', { task_id: 'task-demo', state: outcome, outcome, ended_at_ms: now, reason });
  for (const res of state.observe) res.write(`event: observe.end\ndata: ${JSON.stringify({ reason: 'task_ended', task_id: 'task-demo' })}\n\n`);
  for (const res of [...state.observe]) { try { res.end(); } catch { /* gone */ } state.observe.delete(res); }
  state.observeOpen = state.observe.size;
  return { task_id: 'task-demo', state: outcome, ended_at_ms: now, reason };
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
  if (method === 'GET' && pathname === '/api/panel') {
    // The scheduler consumes a manual request within one poll (here 250 ms) and records the
    // check then — never synchronously in the POST handler.
    if (state.pendingPanelCheckAt !== null && state.pendingPanelCheckAt !== undefined && state.now() >= state.pendingPanelCheckAt) {
      state.pendingPanelCheckAt = null;
      state.panelCheckAt = state.now();
      state.panelCheckTrigger = 'schedule';
    }
    return reply(200, panelDoc(state, base));
  }
  if (method === 'POST' && pathname === '/api/panel/update') {
    // Axum `Form` only accepts urlencoded bodies: a JSON POST is refused with 415 before the
    // handler. Keeping that here stops the gate from hiding a wrong client again.
    const contentType = String(req.headers['content-type'] ?? '');
    if (!/^application\/x-www-form-urlencoded/i.test(contentType)) {
      return reply(415, { error: 'unsupported_media_type', message: 'POST /api/panel/update expects application/x-www-form-urlencoded' });
    }
    state.updateRequests += 1;
    state.pendingPanelCheckAt = state.now() + 250;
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
  if (method === 'POST' && pathname === '/api/local/operator/tasks/clear-tests') {
    // Mirrors the device route: only `{}` is accepted, only ended release probes are removed,
    // running probes are counted in kept_running and every other task stays untouched.
    state.clearBodies.push(state.lastBody);
    const body = state.lastBody;
    if (body === null || typeof body !== 'object' || Array.isArray(body) || Object.keys(body).length > 0) {
      return reply(400, { error: 'invalid_request', message: 'the clear-tests body must be {}' });
    }
    const tasks = tasksOf(state);
    const probes = tasks.filter(isTestTask);
    const keptRunning = probes.filter((task) => !isEndedTask(task)).length;
    const ids = probes.filter(isEndedTask).map((task) => task.task_id);
    for (const id of ids) state.removedTasks.add(id);
    const response = { v: 1, ok: true, cleared: ids.length, task_ids: ids, kept_running: keptRunning, at_ms: state.now() };
    state.lastClearResponse = response;
    return reply(200, response);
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
    return reply(200, endDemoTask(state, outcome, state.lastBody?.reason ?? null));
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
        { name: 'records.save', description: 'Save an operation record', annotations: { readOnlyHint: false } },
        { name: 'records.update', description: 'Update an operation record', annotations: { readOnlyHint: false } },
        { name: 'records.delete', description: 'Move an operation record to the recycle bin', annotations: { destructiveHint: true } },
        { name: 'records.restore', description: 'Restore an operation record from the recycle bin', annotations: { readOnlyHint: false } },
        { name: 'records.get', description: 'Read one operation record', annotations: { readOnlyHint: true } },
        { name: 'records.search', description: 'Search operation records', annotations: { readOnlyHint: true } },
        { name: 'records.list', description: 'List operation records', annotations: { readOnlyHint: true } },
        { name: 'loops.start', description: 'Start a repro loop', annotations: { readOnlyHint: false } },
        { name: 'loops.status', description: 'Read one loop status', annotations: { readOnlyHint: true } },
        { name: 'loops.stop', description: 'Stop a loop', annotations: { readOnlyHint: false } },
        { name: 'loops.list', description: 'List recent loops', annotations: { readOnlyHint: true } },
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
      if (name === 'screen.capture') return text({ data: PAGE_B64, width: 742, height: 488 });
      if (name === 'terminal.list') return text([]);
      if (name === 'files.list') {
        // A subfolder over the page's 5000-entry display bound: the page must keep its first page
        // (so `nested` stays reachable) and name the real total instead of throwing it away.
        if (args.path === 'docs') {
          return text({
            entries: [
              { name: 'nested', kind: 'directory', len: 0 },
              { name: 'huge.txt', kind: 'file', len: 12 }
            ],
            offset: 0,
            total: 6000,
            next_offset: 2
          });
        }
        // The page pages a folder larger than one page; split the fixture root over two pages so
        // the real-browser run exercises next_offset rather than only the happy path.
        const entries = args.root === 'shared'
          ? []
          : [
              { name: 'docs', kind: 'directory', len: 0 },
              { name: 'notes.txt', kind: 'file', len: 12 },
              { name: 'readme.md', kind: 'file', len: 5 }
            ];
        if (typeof args.offset === 'number') {
          const offset = Math.max(0, args.offset);
          const page = entries.slice(offset, offset + 2);
          return text({
            entries: page,
            offset,
            total: entries.length,
            next_offset: offset + page.length < entries.length ? offset + page.length : null
          });
        }
        return text(entries);
      }
      if (name === 'files.read') return text('meeting notes\nthe checkout layout fix is tracked in task-demo');
      if (name === 'files.write') {
        state.filesWrites.push({ path: args.path ?? null, encoding: args.encoding ?? 'utf8', content: args.content ?? '' });
        return text({ path: args.path ?? '', bytes: typeof args.content === 'string' ? args.content.length : 0 });
      }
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
      // ── 2.2.22 operation records and loops fixture ─────────────────────────────────────────
      if (name === 'records.list' || name === 'records.search') {
        const linkedTask = typeof args.task_id === 'string' && args.task_id !== '' ? args.task_id : null;
        state.recordsCalls.push({ tool: name, query: args.query ?? null, tags: args.tags ?? null, deleted: args.deleted === true, task_id: linkedTask });
        const deleted = args.deleted === true;
        const limit = Math.min(50, Math.max(1, Number.isFinite(args.limit) ? args.limit : 20));
        const query = name === 'records.search' && typeof args.query === 'string' ? args.query.trim().toLowerCase() : '';
        const wantedTags = Array.isArray(args.tags) ? args.tags.map((tag) => String(tag).toLowerCase()) : [];
        const tag = typeof args.tag === 'string' ? args.tag.toLowerCase() : null;
        let rows = state.records.filter((record) => record.deleted === deleted);
        if (name === 'records.search' && linkedTask !== null) rows = rows.filter((record) => record.task_id === linkedTask);
        if (query !== '') {
          const haystack = (record) => [record.title, record.scenario, record.verification, record.notes, ...record.steps, ...record.tags].join('\n').toLowerCase();
          rows = rows.filter((record) => haystack(record).includes(query));
        }
        if (tag !== null) rows = rows.filter((record) => record.tags.some((entry) => entry.toLowerCase() === tag));
        if (wantedTags.length > 0) rows = rows.filter((record) => wantedTags.every((entry) => record.tags.some((tagged) => tagged.toLowerCase() === entry)));
        rows.sort((left, right) => right.updated_at_ms - left.updated_at_ms);
        const total = rows.length;
        const records = rows.slice(0, limit).map((record) => recordSummaryOf(state, record));
        return text({ records, count: records.length, total, limit, deleted, usage: recordsUsageOf(state) });
      }
      if (name === 'records.get') {
        const record = state.records.find((entry) => entry.id === args.id);
        if (record === undefined) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `records.get: record_not_found: no record ${String(args.id)}` } });
        }
        state.recordsCalls.push({ tool: name, id: record.id });
        const evidence = recordEvidenceOf(state, record.id);
        return text({ ...record, last_loop: evidence.last_loop, active_loop: evidence.active_loop });
      }
      if (name === 'records.save') {
        const id = `rec-gate-${++state.recordsSeq}`;
        const linkedTask = typeof args.task_id === 'string' && args.task_id !== '' ? args.task_id : null;
        const record = {
          id, revision: 1,
          title: String(args.title ?? ''), scenario: String(args.scenario ?? ''),
          steps: Array.isArray(args.steps) ? args.steps.map(String) : [],
          verification: String(args.verification ?? ''), notes: String(args.notes ?? ''),
          tags: Array.isArray(args.tags) ? args.tags.map(String) : [],
          ...(args.repro === undefined || args.repro === null ? {} : { repro: args.repro }),
          created_at_ms: state.now(), updated_at_ms: state.now(), machine_id: DEVICE_ID, task_id: linkedTask,
          run_ids: [], source: 'operator', author: { kind: 'operator', name: 'operator' },
          updated_by: { kind: 'operator', name: 'operator' }, use_count: 0, last_used_at_ms: null,
          redacted: false, deleted: false
        };
        state.records.push(record);
        state.recordsCalls.push({ tool: name, id, task_id: linkedTask });
        return text({ saved: true, id, revision: 1, title: record.title, redacted: false, created_at_ms: record.created_at_ms, updated_at_ms: record.updated_at_ms, task_id: linkedTask });
      }
      if (name === 'records.update') {
        const record = state.records.find((entry) => entry.id === args.id);
        if (record === undefined) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `records.update: record_not_found: no record ${String(args.id)}` } });
        }
        if (args.revision !== record.revision) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `records.update: record_conflict: expected revision ${record.revision}, got ${String(args.revision)}` } });
        }
        for (const key of ['title', 'scenario', 'verification', 'notes']) {
          if (typeof args[key] === 'string') record[key] = args[key];
        }
        if (Array.isArray(args.steps)) record.steps = args.steps.map(String);
        if (Array.isArray(args.tags)) record.tags = args.tags.map(String);
        if (args.repro === null) delete record.repro;
        else if (args.repro !== undefined) record.repro = args.repro;
        record.revision += 1;
        record.updated_at_ms = state.now();
        record.updated_by = { kind: 'operator', name: 'operator' };
        state.recordsCalls.push({ tool: name, id: record.id });
        return text({ updated: true, id: record.id, revision: record.revision, redacted: false, updated_at_ms: record.updated_at_ms, use_count: record.use_count });
      }
      if (name === 'records.delete' || name === 'records.restore') {
        const record = state.records.find((entry) => entry.id === args.id);
        const tool = name === 'records.delete' ? 'records.delete' : 'records.restore';
        if (record === undefined) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `${tool}: record_not_found: no record ${String(args.id)}` } });
        }
        if (args.revision !== record.revision) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `${tool}: record_conflict: expected revision ${record.revision}, got ${String(args.revision)}` } });
        }
        record.deleted = name === 'records.delete';
        record.revision += 1;
        record.updated_at_ms = state.now();
        record.updated_by = { kind: 'operator', name: 'operator' };
        state.recordsCalls.push({ tool, id: record.id });
        return text(name === 'records.delete'
          ? { deleted: true, id: record.id, revision: record.revision }
          : { restored: true, id: record.id, revision: record.revision, deleted: false, updated_at_ms: record.updated_at_ms });
      }
      if (name === 'records.manage') {
        const record = state.records.find((entry) => entry.id === args.id);
        if (record === undefined || record.deleted !== true) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `records.manage: record_not_found: no deleted record ${String(args.id)}` } });
        }
        state.records = state.records.filter((entry) => entry.id !== record.id);
        state.recordsCalls.push({ tool: name, id: record.id });
        return text({ purged: true, id: record.id, title: record.title });
      }
      if (name === 'loops.list') {
        const limit = Math.min(50, Math.max(1, Number.isFinite(args.limit) ? args.limit : 10));
        const loops = [...state.loops].sort((left, right) => right.started_at_ms - left.started_at_ms).slice(0, limit).map(loopSummaryOf);
        return text({ loops, count: loops.length, limit });
      }
      if (name === 'loops.status') {
        const loop = state.loops.find((entry) => entry.loop_id === args.loop_id);
        if (loop === undefined) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `loops.status: loop_not_found: no loop ${String(args.loop_id)}` } });
        }
        return text(loopSummaryOf(loop));
      }
      if (name === 'loops.stop') {
        const loop = state.loops.find((entry) => entry.loop_id === args.loop_id);
        if (loop === undefined) {
          return reply(200, { jsonrpc: '2.0', id: body.id ?? null, error: { code: -32000, message: `loops.stop: loop_not_found: no loop ${String(args.loop_id)}` } });
        }
        const requested = loop.state === 'running' || loop.state === 'stopping';
        if (requested) {
          loop.state = 'stopped';
          loop.ended_at_ms = state.now();
          loop.stop_reason = 'operator';
          loop.iteration = loop.completed_iterations;
        }
        state.recordsCalls.push({ tool: name, id: loop.loop_id });
        return text({
          loop_id: loop.loop_id, state: loop.state, stop_requested: requested, already_terminal: !requested,
          completed_iterations: loop.completed_iterations, failures: loop.failures, record_id: loop.record_id,
          record_title: loop.record_title, record_revision: loop.record_revision, started_at_ms: loop.started_at_ms,
          ended_at_ms: loop.ended_at_ms ?? null, stop_reason: loop.stop_reason ?? null, iterations: loop.iterations
        });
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
    state.tokenMintBodies = state.tokenMintBodies ?? [];
    state.tokenMintBodies.push(body);
    const name = typeof body.name === 'string' ? body.name.trim() : '';
    const deviceIds = Array.isArray(body.device_ids) ? body.device_ids.filter((id) => typeof id === 'string') : [];
    if (name === '') return reply(400, { error: 'invalid_request', message: 'a token name is required' });
    if (deviceIds.length === 0) return reply(400, { error: 'invalid_request', message: 'choose at least one machine' });
    state.tokenSeq += 1;
    const id = `tok${state.tokenSeq}`;
    const record = { id, name, kind: 'fleet', device_ids: deviceIds, tools: Array.isArray(body.tools) ? body.tools : [], allow_destructive: body.allow_destructive === true, created_ms: state.now(), expires_ms: typeof body.expires_in_s === 'number' ? state.now() + body.expires_in_s * 1000 : null, revoked: false };
    state.tokens.push(record);
    state.clients.push({ client_key: `token:${id}`, credential: { kind: 'fleet_token', id }, label: name, client: null, connected: false, tools_profile: 'core', last_seen_ms: null, recent_task: null });
    return reply(200, { token: `fleet-token-${id}-secret`, token_record: record, pending_sync: false });
  }
  if (method === 'DELETE' && /^\/api\/group\/tokens\/[^/]+$/.test(pathname)) {
    const id = decodeURIComponent(pathname.split('/')[4]);
    const token = state.tokens.find((entry) => entry.id === id);
    if (token === undefined) return reply(404, { error: 'no_such_token', message: 'no such token' });
    token.revoked = true;
    state.clients = state.clients.filter((entry) => entry.client_key !== `token:${id}`);
    return reply(200, { revoked: true, pending_sync: false });
  }
  if (pathname === '/api/group/epoch' && method === 'GET') return reply(200, { epoch: 7, tokens_epoch: 7 });
  if (pathname === '/api/group/epoch/bump' && method === 'POST') return reply(200, { epoch: 8, tokens_epoch: 8 });
  if (pathname === '/api/group/proposals') return reply(200, groupProposalsDoc(state));
  if (pathname === '/api/group/recovery') return reply(200, groupRecoveryDoc());
  if (pathname === '/api/group/invites' && method === 'GET') return reply(200, groupInvitesDoc(state));
  if (pathname === '/api/group/invite') return reply(200, { invite: null });
  // 2026-12-27 page access + update/rollback routes (R4 backend; loopback same-origin only).
  if (method === 'POST' && pathname === '/api/local/install-token/rotate') {
    state.installRotations = (state.installRotations ?? 0) + 1;
    state.installToken = `install-token-rotated-${state.installRotations}-secret`;
    const install = state.clients.find((entry) => entry.client_key === 'install');
    if (install !== undefined) {
      install.connected = false;
      install.last_seen_ms = state.now();
    }
    return reply(200, { rotated: true });
  }
  if (method === 'POST' && pathname === '/api/local/connect') {
    state.connectCalls = (state.connectCalls ?? 0) + 1;
    if (state.connectFails === true) return reply(503, { error: 'install_token_unavailable' });
    const endpoint = `${base}/mcp`;
    const config = [
      '- id: mcp-summrise-local',
      "  name: '@deepseek-ai/dsh-mcp-client'",
      '  config:',
      '    serverName: summrise',
      '    transport: streamable-http',
      `    url: ${endpoint}`,
      '    headers:',
      `      Authorization: 'Bearer ${state.installToken}'`,
      '      X-Summrise-Client-Id: dsh-local',
      '      X-Summrise-Client-Name: DeepSeek Harness',
      '    toolLoading: on-demand',
      '    toolCallTimeoutMs: 120000',
      ''
    ].join('\n');
    const install = state.clients.find((entry) => entry.client_key === 'install');
    if (install !== undefined) {
      install.connected = true;
      install.last_seen_ms = state.now();
    }
    return reply(200, { endpoint, token: state.installToken, config });
  }
  if (method === 'GET' && pathname === '/api/local/update') {
    const previous = state.updatePrevious === undefined ? { version: '2.2.7', channel: 'canary' } : state.updatePrevious;
    const current = state.rollbackCurrent ?? { version: RELEASE, channel: 'canary' };
    const can = state.updateCanRollback !== false && previous !== null;
    // Close the keep-alive socket: Chromium otherwise retries a POST whose connection drops
    // before any response byte when it rides the same reused socket.
    return reply(200, {
      current,
      previous,
      can_rollback: can,
      rollback_version: can ? previous.version : null,
      reason: can ? null : (state.updateReason ?? 'no_previous_version'),
      install_root: '/opt/summrise'
    }, { connection: 'close' });
  }
  if (method === 'POST' && pathname === '/api/local/update/rollback') {
    state.rollbackPosts = (state.rollbackPosts ?? 0) + 1;
    const previous = state.updatePrevious === undefined ? { version: '2.2.7', channel: 'canary' } : state.updatePrevious;
    if (state.updateCanRollback === false || previous === null) {
      return reply(409, { error: { code: 'no_previous_version', message: 'no previous version is recorded' }, code: 'no_previous_version', message: 'no previous version is recorded' });
    }
    state.rollbackCurrent = { version: previous.version, channel: previous.channel ?? 'canary' };
    if (state.rollbackDrop === true) {
      // The service exits while handing off: the response is lost, the next read reports the new version.
      entry.status = 502;
      req.socket.destroy();
      return undefined;
    }
    return reply(200, { status: 'rollback_handed_off', version: previous.version });
  }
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
// ── legs (2026-12-27 one-task/one-thread shell) ────────────────────────────────────────────────
const shot = (page, evidenceDir, name) => page.screenshot({ path: path.join(evidenceDir, name) });
const scrollThreadTop = (page) => page.evaluate(() => {
  const wrap = document.querySelector('.dh-thread-wrap');
  if (wrap) wrap.scrollTop = 0;
});

async function runLocalLeg(browser, html, evidenceDir) {
  const state = createState({ joined: false });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: false, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(() => page.locator('[data-lf-onboarding]').isVisible(), { label: 'onboarding card' });
    const onboardingText = await page.locator('body').innerText();
    for (const choice of ['仅使用本机', '创建群组', '加入群组']) assert(onboardingText.includes(choice), `onboarding choice ${choice}`);
    assert(onboardingText.includes('仅使用本机（推荐）'), 'onboarding recommends using this machine only');
    // First-run copy names only the tray stop action; the script path is not first-level copy.
    assert(onboardingText.includes('屏幕右下角任务栏的 Summrise 图标') && onboardingText.includes('Stop AI Work'), 'onboarding names the tray stop action and where it lives');
    assert(!onboardingText.includes('scripts/operator-stop'), 'onboarding hides the script stop path');
    assert(!/暂停、接管与确认只在任务所在机器的本机页面/.test(onboardingText), 'onboarding does not claim local-page pause/approval controls');
    await shot(page, evidenceDir, 'onboarding.png');
    // Create-group guidance: offline key preparation, a copyable command and the local-only way out.
    await page.click('[data-lf-onboard-create]');
    await waitFor(async () => (await page.locator('[data-lf-create-name]').count()) === 1, { label: 'create group sheet' });
    const createText = await page.locator('[data-lf-group-panel]').innerText();
    for (const needle of ['恢复密钥', 'anchor-keygen', '复制命令', '不需要创建群组', '离线电脑', 'anchor.seed', 'anchor.pub']) assert(createText.includes(needle), `create group guidance ${needle}`);
    // The command is copy-pasteable on Windows: a concrete path, no `<placeholder>` (PowerShell
    // treats `<` as redirection), and the copy button carries the same string.
    const anchorCommand = await page.locator('[data-lf-create-anchor-command="true"]').innerText();
    assert(anchorCommand.includes('--out D:\\summrise-anchor'), `anchor command example: ${anchorCommand}`);
    assert(!anchorCommand.includes('<'), `anchor command has no angle-bracket placeholder: ${anchorCommand}`);
    assert(!createText.includes('<offline-dir>'), 'create guidance has no <offline-dir> placeholder');
    assert(!createText.includes('在这台电脑上运行下面的命令'), 'anchor key is generated off this computer');
    assert(!createText.includes('64-hex anchor public key'), 'anchor placeholder is localized');
    assertEqual(await page.locator('[data-lf-create-anchor-command-copy]').count(), 1, 'anchor command copy button');
    // The secondary button goes back to the onboarding choices, never sideways into Join group.
    assertEqual(await page.locator('[data-lf-create-back]').innerText(), '返回选择', 'create back label');
    // Primary and secondary actions sit on one row (X-05): same centre line, secondary to the right.
    const createBox = await page.locator('[data-lf-create-submit]').boundingBox();
    const backBox = await page.locator('[data-lf-create-back]').boundingBox();
    assert(createBox !== null && backBox !== null, 'create actions have layout boxes');
    assert(
      Math.abs(createBox.y + createBox.height / 2 - (backBox.y + backBox.height / 2)) <= 4,
      `create and back actions share one row: ${JSON.stringify({ createBox, backBox })}`
    );
    assert(
      backBox.x >= createBox.x + createBox.width,
      `back action sits after create action: ${JSON.stringify({ createBox, backBox })}`
    );
    await page.locator('[data-lf-create-back]').click();
    await waitFor(async () => (await page.locator('[data-lf-group-panel]').count()) === 0, { label: 'create back closes the sheet' });
    await waitFor(() => page.locator('[data-lf-onboarding]').isVisible(), { label: 'onboarding choices after create back' });
    assert((await page.locator('[data-lf-onboarding]').innerText()).includes('仅使用本机（推荐）'), 'create back returns to the three choices');
    await page.click('[data-lf-onboard-create]');
    await waitFor(async () => (await page.locator('[data-lf-create-name]').count()) === 1, { label: 'create group sheet reopened' });
    await settle(page);
    await shot(page, evidenceDir, 'onboarding-create-group.png');
    await page.click('[data-lf-group-close]');
    await waitFor(async () => (await page.locator('[data-lf-group-panel]').count()) === 0, { label: 'create group sheet closed' });
    assertEqual(await page.locator('input[type="password"], input[name*="token" i]').count(), 0, 'no password/token input');
    assertEqual(await page.locator('button, a').filter({ hasText: /^(sign in|log in|login|operator token|use operator token)$/i }).count(), 0, 'no sign-in/token action');
    assert(!/\/(login|auth|logout)(\b|\/)/.test(page.url()), 'no login route');
    await page.click('[data-lf-onboard-use-alone]');
    await waitFor(async () => (await page.locator('[data-lf-home="true"]').count()) === 1, { label: 'home after use alone' });
    assertEqual(new URL(page.url()).hash, '#home', 'local-only lands on #home');
    assertEqual(await page.locator('[data-lf-rail] [data-lf-rail-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-rail-btn')).join(',')), 'home,records,settings', 'three rail destinations');
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').count(), 1, 'one aria-current');
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'home', 'home rail active');
    assertEqual(await page.locator('[aria-current="page"]').count(), 1, 'exactly one aria-current on the page');
    const railText = await page.locator('[data-lf-rail]').innerText();
    for (const label of ['工作台', '操作档案', '设置']) assert(railText.includes(label), `rail label ${label}`);
    assert(!railText.includes('接入与策略') && !railText.includes('本机'), 'rail has no old destinations');
    assertEqual(await page.locator('[data-lf-topbar] [data-lf-brand]').count(), 1, 'brand in topbar');
    await waitFor(async () => (await page.locator('[data-lf-home-empty]').count()) === 1, { label: 'empty home CTA' });
    const homeText = await page.locator('[data-lf-home]').innerText();
    assert(homeText.includes('让 AI 可以操作这台电脑'), 'empty home heading');
    assert(homeText.includes('连接 AI'), 'empty home connect CTA');
    assert(homeText.includes('本机工具'), 'empty home local tools entry');
    assert(!homeText.includes('展开实时画面') && !homeText.includes('Open live view'), 'empty home has no live-view entry');
    assert(!homeText.includes('scripts/operator-stop'), 'empty home hides the script stop path');
    assertEqual(await page.locator('[data-lf-home-tools]').count(), 1, 'local tools entry is a first-level action');
    // No client is connected in the first-run fixture (the real `connected` flag mirrors a live
    // /mcp session): home waits for one and offers the one connect action.
    await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'waiting', { label: 'waiting status with no tasks and a live feed' });
    assert((await page.locator('[data-lf-home-status]').innerText()).includes('还没有 AI 连接'), 'waiting status names the missing connection');
    assertEqual(await page.locator('[data-lf-overlay], [data-lf-desktop], [data-lf-ops], [data-lf-stage]').count(), 0, '2.2.14 workbench hidden by default');
    assertEqual(await count(state, 'GET', '/api/local/tasks'), 1, 'one bounded tasks read at boot');
    assertEqual(await count(state, 'GET', '/events'), 1, 'one /events stream');
    assertEqual(state.requests.find((r) => r.path === '/events')?.search, '?approval_ui=0', 'page declares approval_ui=0');
    assertEqual(await count(state, 'GET', '/api/group/tokens'), 0, 'standalone reads no group tokens');
    assertEqual(await count(state, 'GET', '/api/local/approvals'), 0, 'no approvals read on the home page');
    assertEqual(await count(state, 'GET', '/api/local/operator'), 1, 'one operator snapshot read');
    await assertNoHumanControls(page, state, 'local home');
    await noHorizontalOverflow(page, 'local home 1600');
    await settle(page);
    await shot(page, evidenceDir, 'home-idle.png');

    // 连接 AI → 设置 → AI 接入: page access panel, not the old Access page/sheet.
    await page.click('[data-lf-home-connect]');
    await waitFor(async () => (await page.locator('[data-lf-invite-access]').count()) === 1, { label: 'AI access panel' });
    assertEqual(new URL(page.url()).hash, '#settings/access', 'CTA lands on #settings/access');
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'settings', 'settings rail active');
    assertEqual(await page.locator('[data-lf-settings-tab="access"]').getAttribute('aria-selected'), 'true', 'AI 接入 tab selected');
    const settingsLede = await page.locator('.ds-lede').innerText();
    assert(settingsLede.includes('工具、插件、长期记忆和进程'), `settings lede names long-term memory, not RAM: ${settingsLede}`);
    assert(!settingsLede.includes('工具、插件、内存和进程'), 'settings lede does not call long-term memory 内存');
    assertEqual(await page.locator('[data-lf-access-page], [data-lf-access-mode="page"]').count(), 0, 'old Access page not mounted');
    // Before a client connects, the access page names the connect action and an empty connected
    // list; the install row appears only after the connect flow hands out a code. This is the
    // real backend shape (no contradictory "connected" install row before any /mcp session).
    const accessText = await page.locator('[data-lf-settings-panel="access"]').innerText();
    for (const needle of ['连接 AI', 'AI 连接', '高级选项']) assert(accessText.includes(needle), `access copy ${needle}`);
    assert(accessText.includes('「本机 AI」是这台电脑自带的凭证'), 'AI list explains the built-in credential vs generated connections');
    assert(!accessText.includes('本机 AI 已连接'), 'no connected install row before a client connects');
    assert(!/允许一次|拒绝/.test(accessText), 'no approval controls on the access page');
    assertEqual(await page.locator('[data-lf-access-section="policy"], [data-lf-policy]').count(), 0, 'no approval policy UI on the product path');
    assertEqual(await page.locator('[data-lf-ai-access] input, [data-lf-ai-access] textarea, [data-lf-ai-access] select').count(), 0, 'no input on the one-button page');
    assertEqual(await page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open), false, 'advanced closed by default');

    // A local-credential failure names the next action instead of dumping a token-service error.
    state.connectFails = true;
    await page.click('[data-lf-ai-connect]');
    await waitFor(async () => (await page.locator('[data-lf-ai-connect-error]').count()) === 1, { label: 'connect error' });
    const connectError = await page.locator('[data-lf-ai-connect-error]').innerText();
    assert(connectError.includes('本机凭证') && connectError.includes('手动配置 MCP'), `connect error next action: ${connectError}`);
    assertEqual(await page.locator('[data-lf-ai-connect-result]').count(), 0, 'no code on failure');
    await settle(page);
    await shot(page, evidenceDir, 'settings-access-error.png');

    // Connect: one click builds the standalone connection code; token is copied and drawn, never inline.
    state.connectFails = false;
    await page.click('[data-lf-ai-connect]');
    await waitFor(async () => (await page.locator('[data-lf-ai-connect-status]').getAttribute('data-lf-ai-connect-status')) === 'copied', { label: 'connect copied' });
    const connection = await page.evaluate(() => navigator.clipboard.readText());
    for (const needle of ['summrise://connect?', `endpoint / 地址: ${fixture.base}/mcp`, 'token / 令牌: install-token-gate-secret', 'client id / 客户端 ID: dsh-local', 'client name / 客户端名称: DeepSeek Harness']) {
      assert(connection.includes(needle), `standalone connection ${needle}: ${connection.replace(/\n/g, ' | ').slice(0, 400)}`);
    }
    assertEqual((await page.locator('body').innerText()).includes('install-token-gate-secret'), false, 'token never rendered inline');
    assertEqual(state.connectCalls, 2, 'two connect POSTs: one failed, one ok');
    const qr = page.locator('[data-lf-ai-connect-qr]');
    await waitFor(async () => (await qr.count()) === 1, { label: 'standalone QR shown' });
    const qrSrc = await qr.getAttribute('src');
    assert((qrSrc ?? '').startsWith('data:image/svg+xml;charset=utf-8,'), `QR is an inline SVG: ${(qrSrc ?? '').slice(0, 40)}`);
    const qrSvg = decodeURIComponent((qrSrc ?? '').replace('data:image/svg+xml;charset=utf-8,', ''));
    assert(qrSvg.includes('<svg ') && qrSvg.includes('<path d="M'), 'QR SVG has a matrix');
    const connectPrompt = await page.locator('.dconn-result-prompt').first().innerText();
    assert(connectPrompt.includes('复制后粘贴到你的客户端'), `connect prompt tells the operator to paste the code: ${connectPrompt}`);
    assert(!connectPrompt.includes('扫码'), 'connect prompt never asks the AI to scan the QR');
    const qrBox = await qr.boundingBox();
    assert(qrBox !== null && qrBox.width >= 150 && qrBox.height >= 150, `QR is laid out: ${JSON.stringify(qrBox)}`);
    await waitFor(async () => (await page.locator('[data-lf-ai-client="install"]').count()) === 1, { label: 'install row appears' });
    assert((await page.locator('[data-lf-ai-client="install"]').innerText()).includes('本机 AI'), 'connected install row names 本机 AI');
    await settle(page);
    await shot(page, evidenceDir, 'settings-access.png');

    // Advanced holds the temporary/read-only path (unavailable standalone), manual facts and help.
    await page.click('[data-lf-ai-advanced] > summary');
    await waitFor(async () => page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open), { label: 'advanced opens' });
    const advancedText = await page.locator('[data-lf-ai-advanced]').innerText();
    for (const needle of ['临时只读连接', '加入群组后可用', '手动配置 MCP', '审批与急停说明', 'Stop AI Work']) assert(advancedText.includes(needle), `advanced copy ${needle}`);
    assertEqual((await page.locator('[data-lf-ai-token-file]').textContent()) ?? '', '/tmp/gate/token', 'manual token file');
    assertEqual((await page.locator('[data-lf-ai-token-command]').textContent()) ?? '', 'cat /tmp/gate/token', 'manual token command');
    assertEqual((await page.locator('[data-lf-ai-local-endpoint]').textContent()) ?? '', `${fixture.base}/mcp`, 'manual local endpoint');
    await page.click('[data-lf-ai-copy-token-command]');
    await waitFor(async () => (await page.evaluate(() => navigator.clipboard.readText())) === 'cat /tmp/gate/token', { label: 'token command copied' });
    await page.click('[data-lf-ai-advanced] > summary');
    await waitFor(async () => !(await page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open)), { label: 'advanced closes' });

    // Redirects: #access → #settings/access; #machine/this/tools → 高级; retired local tool tabs → #home.
    await page.evaluate(() => { window.location.hash = '#machine/this/tools'; });
    await waitFor(async () => (await page.locator('[data-lf-settings-panel="advanced"]').count()) === 1, { label: 'advanced tab via legacy hash' });
    await waitFor(async () => new URL(page.url()).hash === '#settings/advanced', { label: 'canonical advanced hash' });
    await waitFor(async () => (await page.locator('[data-lf-machine-tools]').count()) === 1, { label: 'advanced machine tools page' });
    await page.evaluate(() => { window.location.hash = '#machine/this/files'; });
    await waitFor(async () => new URL(page.url()).hash === '#home', { label: 'retired local tab lands on home' });
    await waitFor(async () => (await page.locator('[data-lf-home="true"]').count()) === 1, { label: 'home after retired hash' });
    // Returning home after connecting: the client is connected and no task is running, so home
    // says "AI 已连接，当前没有任务" — never "等待 AI 客户端" or the first-run connect card.
    await waitFor(async () => (await page.locator('[data-lf-home-connected="true"]').count()) === 1, { label: 'connected-idle home after connect' });
    const connectedHome = await page.locator('[data-lf-home]').innerText();
    assert(connectedHome.includes('AI 已连接，当前没有任务'), 'connected-idle heading');
    assert(!connectedHome.includes('让 AI 可以操作这台电脑'), 'connected idle is not the onboarding card');
    await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'idle', { label: 'connected-idle topbar status' });
    assert((await page.locator('[data-lf-home-status]').innerText()).includes('AI 已连接'), 'topbar says connected, not waiting');
    await settle(page);
    await shot(page, evidenceDir, 'home-connected-idle.png');
    await page.evaluate(() => { window.location.hash = '#fleet/machines'; });
    await waitFor(async () => new URL(page.url()).hash === '#settings/devices', { label: 'not-joined fleet hash lands on devices' });

    assertEqual(external.length, 0, 'no external requests');
    // The deliberate connect-failure fallback logs one expected 503 console line; nothing else.
    assertEqual(consoleErrors.filter((line) => !/favicon|status of 503/.test(line)).length, 0, `console errors: ${consoleErrors.join(' | ')}`);
    evidence.shots = ['onboarding.png', 'onboarding-create-group.png', 'home-idle.png', 'settings-access-error.png', 'settings-access.png', 'home-connected-idle.png'];
    return evidence;
  } finally {
    await context.close();
    await fixture.close();
  }
}

async function runHomeLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true, scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(async () => (await page.locator('[data-lf-thread]').count()) === 1, { label: 'task thread' });
    await waitFor(async () => (await page.locator('[data-lf-thread-entry="tr-r5"] [data-lf-thread-output]').count()) === 1, { label: 'run output inline' });
    await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'running', { label: 'running status' });
    await waitFor(async () => (await page.locator('[data-lf-home-others]').count()) === 1, { label: 'other running count' });

    // Header: eyebrow, title, state, source/client/time meta, one read-only + tray stop note.
    assertEqual(await page.locator('[data-lf-thread-eyebrow]').innerText(), 'AI 任务', 'thread eyebrow');
    assertEqual(await page.locator('[data-lf-thread-title]').innerText(), MAIN_TITLE, 'thread title');
    assert((await page.locator('[data-lf-thread-state-tag]').innerText()).includes('进行中'), 'running state tag');
    const meta = await page.locator('[data-lf-thread-meta]').innerText();
    for (const needle of ['来源 本机 AI', '客户端 claude-code 1.0', '开始']) assert(meta.includes(needle), `thread meta ${needle}: ${meta}`);
    const ro = await page.locator('[data-lf-readonly-note]').innerText();
    for (const needle of ['只读查看', '你的 AI 应用', 'DSH', '屏幕右下角任务栏的 Summrise 图标', 'Stop AI Work']) assert(ro.includes(needle), `read-only note ${needle}: ${ro}`);
    assertEqual(await page.locator('.dh-foot-note').count(), 0, 'no footer read-only record note');
    assert(!(await page.locator('[data-lf-thread]').innerText()).includes('只读记录'), 'thread copy has no 只读记录 suffix');
    // 操作显示: the task-attached live card follows the running call and shows the real observe frame.
    await waitFor(async () => (await page.locator('[data-lf-live-output="run"]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'live run tail' });
    assertEqual(await page.locator('[data-lf-live-display]').count(), 1, 'one live display card');
    assertEqual(await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-kind'), 'run', 'live card follows the running runs.exec call');
    assertEqual(await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge'), 'live', 'live card badge');
    assert((await page.locator('[data-lf-live-action]').innerText()).includes('AI 正在：端到端测试'), 'live action line');
    const liveStep = await page.locator('[data-lf-live-step]').innerText();
    for (const needle of ['第 3 步 / 共 5 步', '验证结算流程（端到端）']) assert(liveStep.includes(needle), `live step ${needle}: ${liveStep}`);
    const liveCardText = await page.locator('[data-lf-live-display]').innerText();
    for (const needle of ['操作显示', '只读查看，不会打断 AI', '屏幕右下角任务栏的 Summrise 图标，选择 Stop AI Work']) assert(liveCardText.includes(needle), `live card ${needle}`);
    assertEqual(await page.locator('[data-lf-live-display] [data-lf-live-expand]').count(), 1, 'live card expand button');
    assertEqual(await page.locator('[data-lf-live-display] button').count(), 1, 'the live card has exactly one view-only control (Expand)');
    assertEqual(await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status'), 'running', 'running status');
    const statusText = await page.locator('[data-lf-home-status]').innerText();
    assert(statusText.includes('4 个任务运行中'), `topbar status 4 running: ${statusText}`);
    assertEqual(await page.locator('[data-lf-home-others]').getAttribute('data-lf-home-others'), '3', 'three other running tasks');
    assert((await page.locator('[data-lf-home-others]').innerText()).includes('另外 3 个任务在运行'), 'others sentence');
    assertEqual(await page.locator('[data-lf-home-others]').evaluate((el) => el.tagName), 'BUTTON', 'others indicator is a button');

    // Plan block exists with the client-supplied 5 steps; progress uses real step states.
    assertEqual(await page.locator('[data-lf-thread-plan] [data-lf-thread-step]').count(), 5, 'five plan steps');
    assertEqual(await page.locator('[data-lf-thread-plan-progress]').innerText(), '2 / 5 已完成', 'plan progress');
    assertEqual(await page.locator('[data-lf-thread-plan] [data-lf-thread-step]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-thread-step-state')).join(',')), 'done,done,active,pending,pending', 'plan step states');
    const planText = await page.locator('[data-lf-thread-plan]').innerText();
    for (const step of MAIN_PLAN) assert(planText.includes(step), `plan step ${step}`);

    // Recent tasks column: only explicit tasks with states; selected is the main task. The live
    // fixture keeps updating the other tasks' activity, so the gate checks membership here and
    // the newest-first ordering is covered by localAiModel's unit tests.
    assertEqual(await page.locator('[data-lf-recent-task]').count(), 4, 'four recent tasks');
    assertEqual(await page.locator('[data-lf-recent-task="task-demo"]').getAttribute('aria-current'), 'true', 'selected task marked');
    const recentIds = await page.locator('[data-lf-recent-task]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-recent-task')).sort().join(','));
    assertEqual(recentIds, 'task-auto,task-demo,task-release,task-verify', 'recent task membership');
    const recentText = await page.locator('[data-lf-recent-tasks]').innerText();
    assert(recentText.includes('4 条'), 'recent count');
    for (const needle of ['修复 checkout 布局', '自动巡检测试', '核对 checkout 页面', '发布前校验', '点一条任务回看记录。']) assert(recentText.includes(needle), `recent list ${needle}`);
    assert(!recentText.includes('这里只读显示 AI 做了什么'), 'old long tasks foot copy is gone');
    assert(!recentText.includes('只读记录'), 'tasks column has no read-only record label');
    assertEqual(await page.locator('[data-lf-clear-test-tasks]').count(), 0, 'no clear test-tasks action without ended probes');

    // Thread entries come from records only: calls with tool/title/time/args, inline output, file attachments.
    const entryIds = await page.locator('[data-lf-thread-entry]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-thread-entry')));
    for (const trace of ['tr-f1', 'tr-f5', 'tr-r4', 'tr-r5']) assert(entryIds.includes(trace), `thread entry ${trace}`);
    // Lifecycle/bookkeeping cards never render as activity rows; their ids are absent too.
    const entryTools = await page.locator('[data-lf-thread-entry] .dh-tool').evaluateAll((els) => els.map((el) => el.textContent));
    for (const tool of ['task.begin', 'task.update', 'task.status', 'task.end', 'task.list']) {
      assert(!entryTools.includes(tool), `lifecycle row hidden: ${tool}`);
    }
    for (const trace of ['tr-tb', 'tr-tu', 'tr-ts', 'tr-tl']) assert(!entryIds.includes(trace), `lifecycle entry hidden: ${trace}`);
    const r5 = page.locator('[data-lf-thread-entry="tr-r5"]');
    assert((await r5.innerText()).includes('runs.exec'), 'entry tool chip');
    assert((await r5.innerText()).includes('端到端测试'), 'entry title');
    assert((await r5.getAttribute('data-lf-thread-entry-state')) === 'running', 'running call state');
    assertEqual(await r5.locator('[data-lf-thread-args]').count(), 0, 'runs.exec duplicate args row hidden');
    assertEqual(await page.locator('[data-lf-thread-entry="tr-r4"] [data-lf-thread-args]').count(), 0, 'history runs.exec args row hidden');
    assertEqual(await page.locator('[data-lf-thread-entry="tr-f1"] [data-lf-thread-args]').count(), 1, 'non-run tool keeps its args row');
    assert((await page.locator('[data-lf-thread-entry="tr-f1"] [data-lf-thread-args]').innerText()).includes('src/pages/checkout'), 'non-run args text');
    assertEqual(await page.locator('[data-lf-thread-entry="tr-f1"] [data-lf-thread-attachment]').count(), 1, 'files.read attachment strip');
    assert((await page.locator('[data-lf-thread-entry="tr-f1"] [data-lf-thread-attachment]').innerText()).includes('src/pages/checkout'), 'attachment path');
    // Long output is collapsed with 展开; expanding shows the rest (including the latest tail),
    // 收起 collapses back to the bounded preview.
    assert((await r5.locator('[data-lf-thread-output]').innerText()).includes('Running 3 tests using 1 worker'), 'inline run output preview');
    assert((await r5.locator('.dh-output pre').innerText()).split('\n').length <= 7, 'long output starts collapsed');
    await r5.locator('[data-lf-thread-expand-output]').click();
    await waitFor(async () => (await r5.locator('.dh-output pre').innerText()).includes('等待跳转 /checkout/success'), { label: 'output expanded tail' });
    assert((await r5.locator('.dh-output pre').innerText()).includes('提交订单'), 'output expanded full tail');
    await r5.locator('[data-lf-thread-expand-output]').click();
    await waitFor(async () => !(await r5.locator('.dh-output pre').innerText()).includes('等待跳转 /checkout/success'), { label: 'output collapsed' });
    // No fabricated user-prompt bubble: the thread never renders a user message.
    assertEqual(await page.locator('[data-lf-thread] [data-lf-user-message], .dh-prompt, .dh-user-bubble').count(), 0, 'no user-prompt bubble');
    assert(!/用户说|你说：|User:/.test(await page.locator('[data-lf-thread]').innerText()), 'no fabricated prompt copy');

    await assertNoHumanControls(page, state, 'home running');
    await scrollThreadTop(page);
    await settle(page);
    await noHorizontalOverflow(page, 'home running 1600');
    await shot(page, evidenceDir, 'home-running.png');

    // Paused (operator stop outside the workbench): status + banner with the tray/CLI resume path.
    emit(state, 'operator.paused', { scope: 'all', paused: true, paused_at_ms: state.now() });
    await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'paused', { label: 'paused status' });
    assertEqual(await page.locator('[data-lf-home-paused]').count(), 1, 'paused banner');
    const pausedText = await page.locator('[data-lf-home-paused]').innerText();
    for (const needle of ['AI 已暂停', 'Resume AI Work', '屏幕右下角任务栏的 Summrise 图标', '已完成的结果保留']) assert(pausedText.includes(needle), `paused banner ${needle}: ${pausedText.replace(/\n/g, ' | ')}`);
    assert((await page.locator('[data-lf-home-status]').innerText()).includes('AI 已暂停'), 'topbar paused text');
    await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge')) === 'paused', { label: 'paused live badge' });
    assert((await page.locator('[data-lf-live-action]').innerText()).includes('AI 已暂停'), 'paused live action');
    assert((await page.locator('[data-lf-live-output="run"]').innerText()).includes('等待跳转 /checkout/success'), 'paused live card keeps the last frame');
    await scrollThreadTop(page);
    await settle(page);
    await shot(page, evidenceDir, 'home-paused.png');
    // The page itself has no pause/resume control: only the status text changed.
    assertEqual(await page.locator('[data-lf-pause], [data-lf-home-paused] button').count(), 0, 'no pause control in the page');

    // AI disconnected: honest banner + state, then recover.
    emit(state, 'task.updated', { task_id: MAIN_ID, ai_detached: true, updated_at_ms: state.now() });
    await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'disconnected', { label: 'detached status' });
    assertEqual(await page.locator('[data-lf-home-disconnected]').count(), 1, 'disconnected banner');
    assert((await page.locator('[data-lf-home-disconnected]').innerText()).includes('AI 已断开'), 'disconnected copy');
    assert((await page.locator('[data-lf-home-status]').innerText()).includes('AI 已断开'), 'topbar disconnected text');
    await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge')) === 'disconnected', { label: 'disconnected live badge' });
    assert((await page.locator('[data-lf-live-action]').innerText()).includes('AI 已断开'), 'disconnected live action');
    assert((await page.locator('[data-lf-live-output="run"]').innerText()).includes('等待跳转 /checkout/success'), 'disconnected live card keeps the last frame');
    emit(state, 'task.updated', { task_id: MAIN_ID, ai_detached: false, updated_at_ms: state.now() });
    emit(state, 'operator.resumed', { scope: 'all', paused: false, paused_at_ms: state.now() });
    await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'running', { label: 'recovered running status' });
    assertEqual(await page.locator('[data-lf-home-paused], [data-lf-home-disconnected]').count(), 0, 'banners cleared after recover');
    await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge')) === 'live', { label: 'live badge returns after recover' });

    // 本机工具: local Terminal/Files/Runs/Screen opens as a plain drawer, not through a
    // live-view overlay and without leaving the task thread behind.
    assertEqual(await page.locator('[data-lf-overlay], [data-lf-desktop], [data-lf-ops], [data-lf-stage]').count(), 0, 'no desktop workbench by default');
    await page.click('[data-lf-home-tools]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').count()) === 1, { label: 'local tools drawer' });
    assertEqual(new URL(page.url()).hash, '#home', 'local tools drawer does not change the address');
    assertEqual(await page.locator('[data-lf-overlay]').count(), 0, 'local tools open without a live-view overlay');
    const toolsText = await page.locator('[data-lf-local-tools]').innerText();
    for (const needle of ['本机工具', '终端', '文件', '运行', '屏幕']) assert(toolsText.includes(needle), `local tools ${needle}`);
    // The drawer's legacy Terminal page follows the page locale: Chinese chrome, English-free
    // first screen, and the button keeps its control padding (the old reset clipped "New session").
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="terminal"]').innerText()).includes('这台电脑上的终端'), { label: 'local tools Chinese terminal panel' });
    // Saved connections fold: open it to read the presets empty state.
    await page.click('[data-lf-local-tools-body="terminal"] details.terminal-presets summary');
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="terminal"]').innerText()).includes('还没有保存的连接。'), { label: 'local tools Chinese saved connections' });
    const terminalText = await page.locator('[data-lf-local-tools-body="terminal"]').innerText();
    for (const needle of ['新建终端', '连接 SSH / 串口…', '刷新', '保存的连接（SSH / 串口）', '保存连接', '还没有保存的连接。']) {
      assert(terminalText.includes(needle), `local tools Chinese ${needle}: ${terminalText.replace(/\n/g, ' | ').slice(0, 500)}`);
    }
    for (const banned of ['New session', 'Connect…', 'Saved connections', 'Refresh', 'No saved connections', 'Sessions on this machine']) {
      assert(!terminalText.includes(banned), `local tools terminal has no raw English ${banned}`);
    }
    await noOverflowingContent(page, '[data-lf-local-tools-body="terminal"]', 'local tools terminal');
    const newSessionFit = await page.locator('[data-lf-local-tools-body="terminal"] button', { hasText: '新建终端' }).first().evaluate((el) => {
      const style = getComputedStyle(el);
      return {
        sw: el.scrollWidth,
        cw: el.clientWidth,
        pl: parseFloat(style.paddingLeft),
        pr: parseFloat(style.paddingRight)
      };
    });
    assert(newSessionFit.sw <= newSessionFit.cw + 2, `New session label fits its button: ${JSON.stringify(newSessionFit)}`);
    assert(newSessionFit.pl > 0 && newSessionFit.pr > 0, `New session button keeps control padding: ${JSON.stringify(newSessionFit)}`);
    await assertNoHumanControls(page, state, 'local tools');
    await settle(page);
    await shot(page, evidenceDir, 'home-local-tools.png');
    // The Files tab pages the workspace root: the fixture splits its three entries over two pages.
    await page.click('[data-lf-local-tools-tab="files"]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="files"]').innerText()).includes('3 个条目：1 个文件夹，2 个文件。'), { label: 'local tools Files tab listing' });
    const filesText = await page.locator('[data-lf-local-tools-body="files"]').innerText();
    for (const needle of ['文件', '根目录', '工作区', 'notes.txt', 'docs', 'readme.md']) assert(filesText.includes(needle), `local tools Files ${needle}: ${filesText.replace(/\n/g, ' | ').slice(0, 500)}`);
    assertEqual(await page.locator('[data-lf-local-tools-body="files"] [role="alert"]').count(), 0, 'local tools Files tab has no listing error');
    await settle(page);
    await shot(page, evidenceDir, 'home-local-tools-files.png');
    // An oversized folder: the first page is kept (so its subfolder is still reachable), the real
    // total is named, and writes are not disabled by a read failure that never happened.
    await page.locator('[data-lf-local-tools-body="files"] button', { hasText: 'docs' }).first().click();
    await waitFor(async () => (await page.locator('[data-lf-files-truncated="true"]').count()) === 1, { label: 'oversized folder banner' });
    const truncatedText = await page.locator('[data-lf-files-truncated="true"]').innerText();
    for (const needle of ['已显示前 2 个条目', '共 6000 个', '终端']) assert(truncatedText.includes(needle), `oversized banner ${needle}: ${truncatedText}`);
    assertEqual(await page.locator('[data-lf-local-tools-body="files"] [role="alert"]').count(), 0, 'an oversized folder is a note, not a read error');
    assertEqual(await page.locator('[data-lf-local-tools-body="files"] button', { hasText: 'nested' }).count(), 1, 'subfolder in the oversized folder stays reachable');
    await page.locator('#files-new-folder').fill('drafts');
    assertEqual(await page.locator('.files-new button[type="submit"]').isEnabled(), true, 'Create stays available in an oversized folder');
    assertEqual(await page.locator('#files-upload').isEnabled(), true, 'Upload stays available in an oversized folder');
    await shot(page, evidenceDir, 'home-local-tools-files-oversized.png');
    await page.locator('[data-lf-local-tools-body="files"] nav button', { hasText: 'root' }).first().click();
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="files"]').innerText()).includes('notes.txt'), { label: 'root listing after oversized folder' });
    assertEqual(await page.locator('[data-lf-files-truncated="true"]').count(), 0, 'the root has no truncation banner');
    // Upload safety: a same-name upload asks before replacing the machine's file. Cancel sends
    // no write at all; confirming sends exactly one.
    const overwriteDialog = page.getByRole('dialog', { name: '覆盖同名文件？' });
    await page.locator('#files-upload').setInputFiles({ name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('new') });
    await waitFor(async () => (await overwriteDialog.count()) === 1, { label: 'overwrite question for a same-name upload' });
    assertEqual(await page.evaluate(() => document.activeElement?.textContent?.trim() ?? ''), '取消', 'overwrite question focuses Cancel');
    assertEqual(state.filesWrites.length, 0, 'no upload write before the overwrite is confirmed');
    await settle(page);
    await shot(page, evidenceDir, 'home-local-tools-files-overwrite.png');
    await overwriteDialog.getByRole('button', { name: '取消' }).click();
    await waitFor(async () => (await overwriteDialog.count()) === 0, { label: 'cancel closes the overwrite question' });
    assertEqual(state.filesWrites.length, 0, 'a cancelled upload sends no write');
    await page.locator('#files-upload').setInputFiles({ name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('new') });
    await waitFor(async () => (await overwriteDialog.count()) === 1, { label: 'overwrite question again' });
    await overwriteDialog.getByRole('button', { name: '覆盖上传' }).click();
    await waitFor(async () => state.filesWrites.length === 1, { label: 'confirmed overwrite uploads once' });
    assertEqual(state.filesWrites[0].path, 'notes.txt', 'overwrite writes the chosen file');
    assertEqual(state.filesWrites[0].encoding, 'base64', 'upload bytes travel as base64');
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="files"]').innerText()).includes('已将 notes.txt'), { label: 'upload note' });
    // Draft protection: an unsaved edit must survive a tab switch and a drawer close, or the
    // operator must explicitly confirm the discard. Escape on the question cancels the question,
    // never the whole drawer.
    const discardDialog = page.getByRole('dialog', { name: '放弃未保存的更改？' });
    await page.locator('[data-lf-local-tools-body="files"] button', { hasText: 'notes.txt' }).first().click();
    await waitFor(async () => (await page.locator('#files-editor').count()) === 1, { label: 'files editor open' });
    await page.fill('#files-editor', 'meeting notes\nedited draft');
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="files"]').innerText()).includes('有未保存的更改'), { label: 'files dirty marker' });
    await page.click('[data-lf-local-tools-tab="terminal"]');
    await waitFor(async () => (await discardDialog.count()) === 1, { label: 'discard question on tab switch' });
    assertEqual(await page.locator('[data-lf-local-tools]').count(), 1, 'drawer stays while the discard question is open');
    assertEqual(await page.locator('[data-lf-local-tools-body="files"]').count(), 1, 'Files stays active while the question is open');
    assertEqual(await page.evaluate(() => document.activeElement?.textContent?.trim() ?? ''), '取消', 'discard question focuses Cancel');
    await page.keyboard.press('Escape');
    await waitFor(async () => (await discardDialog.count()) === 0, { label: 'Escape cancels the discard question' });
    assertEqual(await page.locator('[data-lf-local-tools]').count(), 1, 'Escape on the question does not close the drawer');
    assertEqual(await page.inputValue('#files-editor'), 'meeting notes\nedited draft', 'draft survives cancelling the question');
    // Cancel keeps the draft; confirming the discard switches tabs and closes the draft.
    await page.click('[data-lf-local-tools-tab="terminal"]');
    await waitFor(async () => (await discardDialog.count()) === 1, { label: 'discard question again' });
    await discardDialog.getByRole('button', { name: '取消' }).click();
    await waitFor(async () => (await discardDialog.count()) === 0, { label: 'cancel closes the discard question' });
    assertEqual(await page.locator('[data-lf-local-tools-body="files"]').count(), 1, 'cancel keeps the Files tab');
    await page.click('[data-lf-local-tools-tab="terminal"]');
    await waitFor(async () => (await discardDialog.count()) === 1, { label: 'discard question third time' });
    await discardDialog.getByRole('button', { name: '放弃更改' }).click();
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="terminal"]').count()) === 1, { label: 'confirming discard switches to terminal' });
    await page.click('[data-lf-local-tools-tab="files"]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="files"]').innerText()).includes('notes.txt'), { label: 'Files returns after discard' });
    assertEqual(await page.locator('#files-editor').count(), 0, 'confirming discard closed the draft editor');
    // Dirty again and close the drawer: the X asks the same question and the draft survives Cancel.
    await page.locator('[data-lf-local-tools-body="files"] button', { hasText: 'notes.txt' }).first().click();
    await waitFor(async () => (await page.locator('#files-editor').count()) === 1, { label: 'files editor reopened' });
    await page.fill('#files-editor', 'meeting notes\nsecond draft');
    await page.click('[data-lf-local-tools-close]');
    await waitFor(async () => (await discardDialog.count()) === 1, { label: 'discard question on drawer close' });
    assertEqual(await page.locator('[data-lf-local-tools]').count(), 1, 'drawer stays while the close question is open');
    await discardDialog.getByRole('button', { name: '放弃更改' }).click();
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').count()) === 0, { label: 'drawer closes after confirming discard' });
    assertEqual(await page.locator('[data-lf-thread]').count(), 1, 'thread visible after closing local tools');
    // Esc closes the drawer too, and never pauses.
    await page.click('[data-lf-home-tools]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').count()) === 1, { label: 'local tools reopened' });
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').count()) === 0, { label: 'Escape closes local tools' });
    assertEqual(await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status'), 'running', 'Escape never pauses');

    // ── Local tool tabs keep their mounted state and the Runs badge reports the loaded count ──
    await page.click('[data-lf-home-tools]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').count()) === 1, { label: 'local tools opened for state checks' });
    await page.click('[data-lf-local-tools-tab="terminal"]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="terminal"]').innerText()).includes('这台电脑上的终端'), { label: 'Terminal mounted for state checks' });
    assertEqual(await page.locator('[data-lf-local-tools-tab="runs"] [data-lf-local-tools-runs-count]').count(), 0, 'Runs count stays hidden until the history is read');
    await page.click('[data-lf-local-tools-tab="runs"]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools-body="runs"] .runs-open').count()) === 4, { label: 'Runs history rows in local tools' });
    await waitFor(async () => (await page.locator('[data-lf-local-tools-tab="runs"] [data-lf-local-tools-runs-count]').count()) === 1, { label: 'Runs count badge after the history read' });
    assertEqual(await page.locator('[data-lf-local-tools-tab="runs"] [data-lf-local-tools-runs-count]').innerText(), '4', 'Runs count shows the four ended runs');
    // Terminal stays mounted but hidden (no background feed) while another tab is active.
    assertEqual(await page.locator('[data-lf-tab="terminal"]').count(), 1, 'Terminal host stays mounted');
    assertEqual(await page.locator('[data-lf-tab="terminal"]').isHidden(), true, 'Terminal host is hidden while Runs is active');
    // Open a run record, then prove it survives switching to Screen and back.
    await page.locator('[data-lf-local-tools-body="runs"] .runs-open').first().click();
    await waitFor(async () => (await page.locator('.runs-detail').count()) === 1, { label: 'Runs record open' });
    assert((await page.locator('.runs-detail').innerText()).includes('run-4'), 'Runs record shows the selected run');
    // Take one Screen capture, then switch away and back: the picture stays, hidden.
    await page.click('[data-lf-local-tools-tab="screen"]');
    await waitFor(async () => (await page.locator('.screen-capture').count()) === 1, { label: 'Screen tab opened' });
    await page.click('.screen-capture');
    await waitFor(async () => (await page.locator('.screen-shot').count()) === 1, { label: 'Screen capture shown' });
    await page.click('[data-lf-local-tools-tab="runs"]');
    await waitFor(async () => (await page.locator('.screen-workspace').isHidden()), { label: 'Screen hidden after switching back to Runs' });
    await waitFor(async () => (await page.locator('.runs-detail').count()) === 1, { label: 'Runs record kept after switching back' });
    assert((await page.locator('.runs-detail').innerText()).includes('run-4'), 'Runs record selection survives a tab switch');
    assertEqual(await page.locator('.screen-shot').count(), 1, 'Screen picture stays mounted while hidden');
    await page.click('[data-lf-local-tools-tab="screen"]');
    await waitFor(async () => (await page.locator('.screen-shot').isVisible()), { label: 'Screen picture is visible again' });
    await page.click('[data-lf-local-tools-tab="terminal"]');
    await waitFor(async () => (await page.locator('[data-lf-tab="terminal"]').isVisible()), { label: 'Terminal returns visible' });
    assertEqual(await page.locator('.runs-page').isHidden(), true, 'Runs stays mounted but hidden while Terminal is active');
    await shot(page, evidenceDir, 'home-local-tools-state.png');
    await page.click('[data-lf-local-tools-close]');
    await waitFor(async () => (await page.locator('[data-lf-local-tools]').count()) === 0, { label: 'local tools closed after state checks' });

    // The old 2.2.14 workbench is now an explicit Advanced debug entry; it keeps its read-only
    // shape and adds no second rail/topbar.
    await page.click('[data-lf-rail-btn="settings"]');
    await waitFor(async () => (await page.locator('[data-lf-settings="true"]').count()) === 1, { label: 'settings for legacy view' });
    await page.click('[data-lf-settings-tab="advanced"]');
    await waitFor(async () => (await page.locator('[data-lf-open-legacy-workbench]').count()) === 1, { label: 'legacy workbench entry' });
    await page.click('[data-lf-open-legacy-workbench]');
    await waitFor(async () => (await page.locator('[data-lf-overlay]').count()) === 1, { label: 'legacy overlay' });
    await waitFor(async () => (await page.locator('[data-lf-live-card]').count()) === 3, { label: 'three live-strip cards' });
    await waitFor(async () => (await page.locator('[data-lf-live-tail="task-auto"]').innerText().catch(() => '')).includes('✓ total.test.ts · 8 tests'), { label: 'auto tail from observe stream' });
    await waitFor(async () => (await page.locator('[data-lf-live-tail="task-release"]').innerText().catch(() => '')).includes('manifest OK · 22 assets'), { label: 'release tail from observe stream' });
    await waitFor(async () => (await page.locator('[data-lf-main-window="runs"]').count()) === 1, { label: 'main Run window' });
    await waitFor(async () => (await page.locator('[data-lf-run-tail]').innerText().catch(() => '')).includes('等待跳转 /checkout/success'), { label: 'main Run tail' });
    assertEqual(await page.locator('[data-lf-ops]').getAttribute('data-lf-ops-task'), MAIN_ID, 'legacy ops shows the main task');
    assertEqual(await page.locator('[data-lf-dock]').count(), 1, 'legacy Dock');
    assertEqual(await page.locator('[data-lf-overlay] [data-lf-rail]').count(), 0, 'overlay carries no second rail');
    assertEqual(await page.locator('[data-lf-overlay] [data-lf-topbar]').count(), 0, 'overlay carries no second topbar');
    assertEqual(await page.locator('[data-lf-rail] [data-lf-rail-btn]').count(), 3, 'three rail destinations remain under the overlay');
    const legacyHead = await page.locator('[data-lf-overlay]').innerText();
    assert(legacyHead.includes('旧版桌面视图（调试）'), 'legacy view is labelled as a debug view');
    assert(!legacyHead.includes('scripts/operator-stop') && !legacyHead.includes('2.2.14'), 'legacy view header has no stale scripts/version copy');
    await assertNoHumanControls(page, state, 'legacy overlay');
    await settle(page);
    await noHorizontalOverflow(page, 'legacy overlay 1600', { allowHeight: true });
    await shot(page, evidenceDir, 'settings-advanced-legacy.png');
    await page.click('[data-lf-overlay-close]');
    await waitFor(async () => (await page.locator('[data-lf-overlay]').count()) === 0, { label: 'legacy overlay closed' });
    assertEqual(await page.locator('[data-lf-settings-panel="advanced"]').count(), 1, 'closing the legacy view returns to Advanced');
    // Reopen from Advanced and close with Escape (never pauses).
    await page.click('[data-lf-open-legacy-workbench]');
    await waitFor(async () => (await page.locator('[data-lf-overlay]').count()) === 1, { label: 'legacy overlay reopened' });
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-overlay]').count()) === 0, { label: 'Escape closes legacy overlay' });
    await page.click('[data-lf-rail-btn="home"]');
    await waitFor(async () => (await page.locator('[data-lf-home="true"]').count()) === 1, { label: 'home after legacy view' });
    assertEqual(await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status'), 'running', 'Escape never pauses');

    // Clicking the other-running indicator jumps to another running task (first other task). This
    // pins the picked task (follow off), so it runs after the legacy-overlay Escape checks above.
    await page.click('[data-lf-home-others]');
    await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) !== MAIN_ID, { label: 'others jumps to another running task' });
    const jumpedTask = await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task');
    assert(['task-auto', 'task-verify', 'task-release'].includes(jumpedTask), `others jumps to a running task: ${jumpedTask}`);
    assertEqual(await page.locator(`[data-lf-recent-task="${jumpedTask}"]`).getAttribute('aria-current'), 'true', 'jumped task is selected in the list');
    await page.click(`[data-lf-recent-task="${MAIN_ID}"]`);
    await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) === MAIN_ID, { label: 'back to the main task' });

    assertEqual(operatorWriteRequests(state).length, 0, 'no operator writes on the home leg');
    assertEqual(await count(state, 'GET', '/events'), 1, 'one /events stream');
    assertEqual(await count(state, 'GET', '/api/local/tasks'), 1, 'one tasks list read (no polling)');
    assertEqual(external.length, 0, 'no external requests');
    assertEqual(consoleErrors.filter((line) => !/favicon/.test(line)).length, 0, `console errors: ${consoleErrors.join(' | ')}`);
  } finally {
    await context.close();
    await fixture.close();
  }

  // ── live panel with several kinds: the tabs switch between the real frames ──────────────────
  {
    const state = createState({ joined: true, scenario: 'windows' });
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-kind')) === 'run', { label: 'windows live card' });
      // A browser task shows its live page picture in the card; a single-kind task gets no tabs.
      await page.click('[data-lf-recent-task="task-verify"]');
      await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-kind')) === 'browser', { label: 'live card on the browser task' });
      await waitFor(async () => (await page.locator('[data-lf-live-display] [data-lf-live-image]').count()) === 1, { label: 'live card browser image' });
      const cardImage = await page.locator('[data-lf-live-display] [data-lf-live-image]').getAttribute('src');
      assert(cardImage !== null && cardImage.startsWith('data:image/png;base64,'), 'live card browser image is a PNG data URL');
      assert((await page.locator('[data-lf-live-action]').innerText()).includes('AI 正在：填写卡号'), 'live browser action');
      assert((await page.locator('[data-lf-live-step]').innerText()).includes('第 2 步 / 共 3 步'), 'live browser step');
      await scrollThreadTop(page);
      await settle(page);
      await shot(page, evidenceDir, 'live-card-browser.png');
      await page.click('[data-lf-live-display] [data-lf-live-expand]');
      await waitFor(async () => (await page.locator('[data-lf-live-panel]').count()) === 1, { label: 'live panel open' });
      const panelText = await page.locator('[data-lf-live-panel]').innerText();
      for (const needle of ['操作显示', '核对 checkout 页面', 'AI 正在：填写卡号', '只读查看，不会打断 AI', 'Esc']) assert(panelText.includes(needle), `live panel ${needle}`);
      assertEqual(await page.locator('[data-lf-live-panel-stage] [data-lf-live-image]').count(), 1, 'live panel browser image');
      assertEqual(await page.locator('[data-lf-live-tab]').count(), 0, 'a single-kind task shows no tabs');
      await noHorizontalOverflow(page, 'live panel 1600', { allowHeight: true });
      await noClippedBoxes(page, '[data-lf-live-overlay]', 'live panel 1600');
      await noOverflowingContent(page, '[data-lf-live-overlay]', 'live panel 1600');
      await settle(page);
      await shot(page, evidenceDir, 'live-expanded.png');
      await page.keyboard.press('Escape');
      await waitFor(async () => (await page.locator('[data-lf-live-overlay]').count()) === 0, { label: 'Escape closes the live panel' });
      assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-live-expand')), 'true', 'focus returns to Expand');

      // Back on the multi-kind task, the expanded view offers 画面 / 终端 / 命令 and each tab
      // shows the matching real frame; the panel fits a 390 phone without clipping.
      await page.click('[data-lf-recent-task="task-demo"]');
      await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-kind')) === 'run', { label: 'live card back on the main task' });
      await page.click('[data-lf-live-display] [data-lf-live-expand]');
      await waitFor(async () => (await page.locator('[data-lf-live-tab]').count()) === 3, { label: 'three live tabs' });
      assertEqual(await page.locator('[data-lf-live-panel] [role="tab"][aria-selected="true"]').getAttribute('data-lf-live-tab'), 'run', 'expanded view follows the current run');
      assertEqual(await page.locator('[data-lf-live-panel-badge]').getAttribute('data-lf-live-panel-badge'), 'live', 'the current run frame is labelled live');
      const tabsText = await page.locator('[data-lf-live-tabs], .dh-live-tabs').innerText();
      for (const needle of ['画面', '终端', '命令']) assert(tabsText.includes(needle), `live tab ${needle}`);
      // Keyboard containment: the dialog opens on Close, Shift+Tab wraps to the last tab, Tab
      // wraps back, and the tablist moves selection/focus with the arrow keys and Home.
      assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-live-close')), 'true', 'live dialog opens on Close');
      await page.keyboard.press('Shift+Tab');
      assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-live-tab')), 'run', 'Shift+Tab wraps to the last tab');
      await page.keyboard.press('Tab');
      assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-live-close')), 'true', 'Tab wraps to Close');
      await page.keyboard.press('Tab');
      assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-live-tab')), 'run', 'Tab reaches the selected tab');
      await page.keyboard.press('ArrowLeft');
      assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-live-tab')), 'terminal', 'ArrowLeft focuses the previous tab');
      assertEqual(await page.locator('[data-lf-live-tab="terminal"]').getAttribute('aria-selected'), 'true', 'ArrowLeft selects the previous tab');
      assert((await page.locator('[data-lf-live-panel-stage]').innerText()).includes('npm run build'), 'ArrowLeft shows the terminal frame');
      await page.keyboard.press('Home');
      assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-live-tab')), 'browser', 'Home focuses the first tab');
      assert((await page.locator('[data-lf-live-panel-stage] [data-lf-live-image]').count()) === 1, 'Home shows the screen frame');
      // The browser frame belongs to an earlier call than the running run, so it must not be
      // presented as the current step's live picture.
      assertEqual(await page.locator('[data-lf-live-panel-badge]').getAttribute('data-lf-live-panel-badge'), 'stale', 'an earlier call frame is marked previous');
      assert((await page.locator('[data-lf-live-panel-stale-note]').innerText()).includes('这一步（端到端测试）没有实时画面'), 'stale panel note names the running step');
      assert((await page.locator('[data-lf-live-panel-stale-note]').innerText()).includes('上一步的画面'), 'stale panel note marks the old frame');
      await page.click('[data-lf-live-tab="browser"]');
      await waitFor(async () => (await page.locator('[data-lf-live-panel-stage] [data-lf-live-image]').count()) === 1, { label: 'panel browser image' });
      const src = await page.locator('[data-lf-live-panel-stage] [data-lf-live-image]').getAttribute('src');
      assert(src !== null && src.startsWith('data:image/png;base64,'), 'panel browser image is a PNG data URL');
      await settle(page);
      await shot(page, evidenceDir, 'live-expanded-browser.png');
      await page.click('[data-lf-live-tab="terminal"]');
      await waitFor(async () => (await page.locator('[data-lf-live-panel-stage] [data-lf-live-output="terminal"]').count()) === 1, { label: 'panel terminal frame' });
      assert((await page.locator('[data-lf-live-panel-stage] [data-lf-live-output="terminal"]').innerText()).includes('npm run build'), 'panel terminal text');
      // The full-window view still fits a 390 phone: no box past the viewport, no content overflowing.
      await page.setViewportSize({ width: 390, height: 844 });
      await settle(page);
      await noHorizontalOverflow(page, 'live panel 390', { allowHeight: true });
      await noClippedBoxes(page, '[data-lf-live-overlay]', 'live panel 390');
      await noOverflowingContent(page, '[data-lf-live-overlay]', 'live panel 390');
      await shot(page, evidenceDir, 'live-expanded-390.png');
      await page.keyboard.press('Escape');
      await waitFor(async () => (await page.locator('[data-lf-live-overlay]').count()) === 0, { label: 'Escape closes the 390 live panel' });
      assertEqual(await page.locator('[data-lf-live-display]').count(), 1, 'card remains after closing the panel');
      assertEqual(operatorWriteRequests(state).length, 0, 'no operator writes from the live panel');
    } finally {
      await context.close();
      await fixture.close();
    }
  }

  // ── clear test tasks: only the ended probe goes; a running probe and real records stay ───────
  {
    const state = createState({ joined: true, scenario: 'clear' });
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await page.setViewportSize({ width: 1878, height: 896 });
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) === MAIN_ID, { label: 'clear scenario main thread' });
      await waitFor(async () => (await page.locator('[data-lf-clear-test-tasks]').count()) === 1, { label: 'clear test tasks action' });
      await noHorizontalOverflow(page, 'clear scenario 1878');
      const clearButton = page.locator('[data-lf-clear-test-tasks]');
      assertEqual(await clearButton.innerText(), '清除发布测试任务 (1)', 'clear action counts only ended probes');
      const clearTitle = (await clearButton.getAttribute('title')) ?? '';
      for (const needle of ['已结束', '不会中断', '真实任务或记录']) assert(clearTitle.includes(needle), `clear tooltip ${needle}: ${clearTitle}`);
      const clearScope = await page.locator('[data-lf-clear-test-scope]').innerText();
      for (const needle of ['已结束的发布验证测试任务', '另有 1 条运行中的测试任务会保留']) {
        assert(clearScope.includes(needle), `clear scope ${needle}: ${clearScope}`);
      }
      assertEqual(await page.locator('[data-lf-recent-task]').count(), 4, 'four fixture tasks before clear');
      // The new action fits the narrow drawer too (390) without horizontal overflow or clipping.
      await page.setViewportSize({ width: 390, height: 844 });
      await settle(page);
      await noHorizontalOverflow(page, 'clear scenario 390', { allowHeight: true });
      await noClippedBoxes(page, '[data-lf-home="true"]', 'clear scenario 390');
      await page.setViewportSize({ width: 1878, height: 896 });
      await settle(page);

      // Pick the ended probe: a history record beside two running tasks (one real, one probe).
      await page.click(`[data-lf-recent-task="${CLEAR_ENDED_ID}"]`);
      await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) === CLEAR_ENDED_ID, { label: 'ended probe thread' });
      await waitFor(async () => (await page.locator('[data-lf-thread-entry="tr-cp"]').count()) === 1, { label: 'ended probe detail' });
      assertEqual(await page.locator('[data-lf-thread-eyebrow]').innerText(), '历史任务', 'probe history eyebrow');
      assert((await page.locator('[data-lf-thread-state-tag]').innerText()).includes('已完成'), 'probe state tag');
      assertEqual(await page.locator('[data-lf-thread-entry="tr-cb"], [data-lf-thread-entry="tr-ce"]').count(), 0, 'probe lifecycle rows hidden');
      assertEqual(await page.locator('[data-lf-thread-entry="tr-cp"] [data-lf-thread-args]').count(), 0, 'probe runs.exec args row hidden');
      await settle(page);
      await shot(page, evidenceDir, 'home-clear-before.png');

      await clearButton.click();
      await waitFor(async () => (await page.locator('[data-lf-clear-test-tasks]').count()) === 0, { label: 'clear action gone after clearing' });
      await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) === MAIN_ID, { label: 'selection falls back to the remaining running task' });
      const clearNotice = await page.locator('[data-lf-clear-test-notice]').innerText();
      for (const needle of ['已清除 1 条发布验证测试任务', '另有 1 条运行中的测试任务保留', '原选中的测试任务已清除']) {
        assert(clearNotice.includes(needle), `clear notice ${needle}: ${clearNotice}`);
      }
      assertEqual(state.clearBodies.length, 1, 'one clear POST');
      assertEqual(JSON.stringify(state.clearBodies[0]), '{}', 'clear request body is {}');
      assertEqual(state.requests.filter((r) => r.method === 'POST' && r.path === '/api/local/operator/tasks/clear-tests').length, 1, 'clear route hit once');
      assertEqual(state.lastClearResponse?.ok, true, 'clear response ok');
      assertEqual(state.lastClearResponse?.cleared, 1, 'clear response cleared count');
      assertEqual(JSON.stringify(state.lastClearResponse?.task_ids), JSON.stringify([CLEAR_ENDED_ID]), 'clear response task ids');
      assertEqual(state.lastClearResponse?.kept_running, 1, 'running probe counted as kept');
      const remainingIds = await page.locator('[data-lf-recent-task]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-recent-task')).sort());
      assertEqual(remainingIds.join(','), [CLEAR_RUNNING_ID, MAIN_ID, REAL_ENDED_ID].sort().join(','), 'only the ended probe was removed');
      assertEqual(await page.locator(`[data-lf-recent-task="${CLEAR_RUNNING_ID}"]`).getAttribute('data-lf-recent-state'), 'running', 'running probe kept running');
      assertEqual(await page.locator(`[data-lf-recent-task="${REAL_ENDED_ID}"]`).getAttribute('data-lf-recent-state'), 'completed', 'real ended record kept');
      await waitFor(async () => (await page.locator('[data-lf-home-status]').innerText()).includes('2 个任务运行中'), { label: 'two tasks running after clear' });
      assertEqual(await page.locator('[data-lf-home-others]').getAttribute('data-lf-home-others'), '1', 'running probe remains the other running task');
      assert((await page.locator('[data-lf-thread-title]').innerText()).includes(MAIN_TITLE), 'falls back to the main running task');
      const operatorWrites = operatorWriteRequests(state);
      assertEqual(operatorWrites.length, 1, `one operator write (clear): ${operatorWrites.map((r) => `${r.method} ${r.path}`).join(' | ')}`);
      assertEqual(operatorWrites[0]?.path, '/api/local/operator/tasks/clear-tests', 'the only operator write is clear-tests');
      assertEqual(await count(state, 'GET', '/api/local/tasks'), 2, 'the task list is re-read once after clearing');
      await settle(page);
      await shot(page, evidenceDir, 'home-clear-after.png');
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  evidence.shots = ['home-running.png', 'home-paused.png', 'live-card-browser.png', 'live-expanded.png', 'live-expanded-browser.png', 'live-expanded-390.png', 'home-local-tools.png', 'home-local-tools-files.png', 'home-local-tools-files-overwrite.png', 'home-local-tools-state.png', 'settings-advanced-legacy.png', 'home-clear-before.png', 'home-clear-after.png'];
  return evidence;
}

async function runStatesLeg(browser, html, evidenceDir) {
  const evidence = {};
  // ── failure: a failed run keeps the task running; the failed entry and status are honest ─────
  {
    const state = createState({ joined: false, scenario: 'failure' });
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-thread-entry="tr-r5"]').count()) === 1, { label: 'failure thread entry' });
      await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'failed', { label: 'failed status' });
      const entry = page.locator('[data-lf-thread-entry="tr-r5"]');
      assertEqual(await entry.getAttribute('data-lf-thread-entry-state'), 'failed', 'failed call state');
      assert((await entry.innerText()).includes('失败'), 'failed entry word');
      assert((await page.locator('[data-lf-home-status]').innerText()).includes('有失败步骤'), 'failed status text');
      assertEqual(await page.locator('[data-lf-home-others]').count(), 0, 'single failure task has no others count');
      assertEqual(await page.locator('[data-lf-home-paused]').count(), 0, 'failed is not paused');
      await waitFor(async () => (await page.locator('[data-lf-live-output="run"]').innerText().catch(() => '')).includes('Error: expected URL'), { label: 'failure live tail' });
      assertEqual(await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge'), 'live', 'failure live badge');
      assert((await page.locator('[data-lf-live-action]').innerText()).includes('最近一步失败'), 'failure live action');
      assert((await page.locator('[data-lf-live-display]').innerText()).includes('只读查看，不会打断 AI'), 'failure live note');
      await assertNoHumanControls(page, state, 'failure');
      await settle(page);
      await shot(page, evidenceDir, 'home-failure.png');
      evidence.failure = { status: await page.locator('[data-lf-home-status]').innerText() };
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  // ── ended: a watched task keeps its final frame in a terminal 已结束 card ────────────────────
  {
    const state = createState({ joined: true, scenario: 'single' });
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge')) === 'live', { label: 'live card before task end' });
      assert((await page.locator('[data-lf-live-output="run"]').innerText()).includes('等待跳转 /checkout/success'), 'live frame before the task ends');

      endDemoTask(state, 'completed');
      await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge')) === 'ended', { label: 'ended badge after task end' });
      const card = page.locator('[data-lf-live-display]');
      assertEqual(await card.getAttribute('data-lf-live-ended'), 'true', 'ended marker');
      assertEqual(await page.locator('[data-lf-live-action]').innerText(), '任务已结束', 'ended action copy');
      assert((await card.innerText()).includes('已结束'), 'ended badge copy');
      assert((await card.innerText()).includes('只读记录；任务已结束。'), 'ended card footer');
      assert((await page.locator('[data-lf-live-output="run"]').innerText()).includes('等待跳转 /checkout/success'), 'final frame stays after the task ends');

      // The read-only view still opens and keeps the retained final frame.
      await page.click('[data-lf-live-expand]');
      await waitFor(async () => (await page.locator('[data-lf-live-panel]').count()) === 1, { label: 'ended expand opens' });
      assert((await page.locator('[data-lf-live-panel-stage]').innerText()).includes('等待跳转 /checkout/success'), 'expanded ended view keeps the final frame');
      await page.keyboard.press('Escape');
      await waitFor(async () => (await page.locator('[data-lf-live-panel]').count()) === 0, { label: 'ended expand closes' });
      await assertNoHumanControls(page, state, 'ended');
      await settle(page);
      await shot(page, evidenceDir, 'home-ended.png');
      evidence.ended = { badge: await page.locator('[data-lf-live-badge-label]').innerText() };
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  // ── history: idle tasks are a read-only past thread; no fabricated running state ────────────
  {
    const state = createState({ joined: true, scenario: 'idle' });
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-home-empty]').count()) === 1, { label: 'idle home empty' });
      assert((await page.locator('[data-lf-home]').innerText()).includes('当前没有 AI 任务'), 'idle heading');
      assertEqual(await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status'), 'idle', 'idle status');
      assertEqual(await page.locator('[data-lf-thread]').count(), 0, 'no selected thread while idle');
      assertEqual(await page.locator('[data-lf-recent-task]').count(), 4, 'recent history tasks listed');
      assertEqual(await page.locator('[data-lf-live-display]').count(), 0, 'idle empty page has no live card');
      await settle(page);
      await shot(page, evidenceDir, 'home-idle-history.png');
      // Clicking a past task opens the same thread marked 历史任务 (the one read-only note lives in the header).
      await page.click('[data-lf-recent-task="task-demo"]');
      await waitFor(async () => (await page.locator('[data-lf-thread]').count()) === 1, { label: 'history thread' });
      assertEqual(await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task'), 'task-demo', 'history thread is the picked task');
      assertEqual(await page.locator('[data-lf-recent-task="task-demo"]').getAttribute('aria-current'), 'true', 'picked history task is marked');
      assertEqual(await page.locator('[data-lf-recent-task][aria-current="true"]').count(), 1, 'one selected history task');
      assertEqual(await page.locator('[data-lf-thread]').getAttribute('data-lf-thread-history'), 'true', 'history marker');
      const eyebrow = await page.locator('[data-lf-thread-eyebrow]').innerText();
      assertEqual(eyebrow, '历史任务', 'history eyebrow');
      assert((await page.locator('[data-lf-thread-state-tag]').innerText()).includes('已中止'), 'history state tag');
      assertEqual(await page.locator('[data-lf-home-paused], [data-lf-home-disconnected], [data-lf-home-reconnect]').count(), 0, 'history has no live banners');
      assertEqual(await page.locator('[data-lf-live-display]').count(), 0, 'history task has no live card');
      await assertNoHumanControls(page, state, 'history');
      await settle(page);
      await shot(page, evidenceDir, 'home-history.png');
      evidence.history = { eyebrow, state: await page.locator('[data-lf-thread-state-tag]').innerText() };
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  // ── history beside one running task: the topbar names the running count, not "AI is working" ──
  {
    const state = createState({ joined: false, scenario: 'history-other' });
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) === MAIN_ID, { label: 'history-other main thread' });
      await page.click(`[data-lf-recent-task="${REAL_ENDED_ID}"]`);
      await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) === REAL_ENDED_ID, { label: 'history-other ended task selected' });
      await waitFor(async () => (await page.locator('[data-lf-thread-entry="tr-rx"]').count()) === 1, { label: 'history-other detail loaded' });
      assertEqual(await page.locator('[data-lf-thread-eyebrow]').innerText(), '历史任务', 'history-other eyebrow');
      assert((await page.locator('[data-lf-thread-state-tag]').innerText()).includes('已完成'), 'history-other state tag');
      // One other task is running; the selected record is not it, so the topbar names the count.
      const statusText = await page.locator('[data-lf-home-status]').innerText();
      assert(statusText.includes('1 个任务运行中'), `history-other status names the running count: ${statusText}`);
      assert(!statusText.includes('AI 正在操作'), `history-other status does not claim AI is working: ${statusText}`);
      const othersButton = page.locator('[data-lf-home-others]');
      assertEqual(await othersButton.getAttribute('data-lf-home-others'), '1', 'one other running task');
      assertEqual(await othersButton.evaluate((el) => el.tagName), 'BUTTON', 'others indicator is clickable');
      assert((await othersButton.innerText()).includes('另外 1 个任务在运行'), 'history-other others sentence');
      // Lifecycle rows stay hidden; task.handback stays visible; runs.exec args stay hidden.
      assertEqual(await page.locator('[data-lf-thread-entry="tr-rb"], [data-lf-thread-entry="tr-re"]').count(), 0, 'history-other lifecycle rows hidden');
      assertEqual(await page.locator('[data-lf-thread-entry="tr-rh"]').count(), 1, 'history-other handback action visible');
      assert((await page.locator('[data-lf-thread-entry="tr-rh"]').innerText()).includes('task.handback'), 'handback tool chip');
      assertEqual(await page.locator('[data-lf-thread-entry="tr-rx"] [data-lf-thread-args]').count(), 0, 'history-other runs.exec args hidden');
      await scrollThreadTop(page);
      await settle(page);
      await shot(page, evidenceDir, 'home-history-other.png');
      // Clicking the indicator jumps to that running task and restores "AI is working".
      await othersButton.click();
      await waitFor(async () => (await page.locator('[data-lf-thread-task]').getAttribute('data-lf-thread-task')) === MAIN_ID, { label: 'others jumps to the running task' });
      await waitFor(async () => (await page.locator('[data-lf-home-status]').innerText()).includes('AI 正在操作'), { label: 'running task restores AI is working' });
      assertEqual(await page.locator('[data-lf-home-others]').count(), 0, 'no others left on the running task');
      await assertNoHumanControls(page, state, 'history-other');
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  // ── reconnect: a lost live connection keeps the last frame and labels itself, then recovers ──
  {
    const state = createState({ joined: false, scenario: 'single' });
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-thread]').count()) === 1, { label: 'single thread' });
      await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'running', { label: 'single running' });
      state.offline = true;
      for (const res of [...state.sse]) { try { res.end(); } catch { /* gone */ } }
      state.sse.clear();
      await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'reconnecting', { label: 'reconnecting status', timeoutMs: 15000 });
      assertEqual(await page.locator('[data-lf-home-reconnect]').count(), 1, 'reconnect banner');
      assert((await page.locator('[data-lf-home-reconnect]').innerText()).includes('正在重连'), 'reconnect sentence');
      assert((await page.locator('[data-lf-home-status]').innerText()).includes('实时连接中断'), 'topbar reconnect text');
      assertEqual(await page.locator('[data-lf-thread-entry="tr-r5"]').count(), 1, 'last frame kept during reconnect');
      await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge')) === 'reconnecting', { label: 'reconnecting live badge' });
      assert((await page.locator('[data-lf-live-action]').innerText()).includes('连接中断，正在重连'), 'reconnect live action');
      assert((await page.locator('[data-lf-live-output="run"]').innerText()).includes('等待跳转 /checkout/success'), 'reconnect live card keeps the last frame');
      await settle(page);
      await shot(page, evidenceDir, 'home-reconnecting.png');
      state.offline = false;
      await waitFor(async () => ['running', 'failed', 'idle'].includes(await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')), { label: 'recovered after reconnect', timeoutMs: 20000 });
      await waitFor(async () => (await page.locator('[data-lf-home-reconnect]').count()) === 0, { label: 'reconnect banner cleared' });
      await waitFor(async () => (await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge')) === 'live', { label: 'live badge returns after reconnect' });
      assertEqual(operatorWriteRequests(state).length, 0, 'no operator writes while reconnecting');
      evidence.reconnect = { recovered: await page.locator('[data-lf-home-status]').innerText() };
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  evidence.shots = ['home-failure.png', 'home-ended.png', 'home-idle-history.png', 'home-history.png', 'home-history-other.png', 'home-reconnecting.png'];
  return evidence;
}

async function runLayoutLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true, scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  const evidence = { widths: [] };
  try {
    await goto(page, fixture.base);
    await waitFor(async () => (await page.locator('[data-lf-thread]').count()) === 1, { label: 'layout thread' });
    await waitFor(async () => (await page.locator('[data-lf-thread-entry="tr-r5"]').count()) === 1, { label: 'layout entries' });
    await settle(page);
    for (const width of [1878, 1600, 1280, 1200, 980, 860, 760, 560, 390]) {
      const height = width <= 760 ? 844 : 896;
      await page.setViewportSize({ width, height });
      await settle(page);
      await noHorizontalOverflow(page, `home@${width}`, { allowHeight: true });
      await noClippedBoxes(page, '[data-lf-home="true"]', `home@${width}`);
      const info = await page.evaluate(() => {
        const wrap = document.querySelector('.dh-thread-wrap');
        const home = document.querySelector('[data-lf-home]');
        const topbar = document.querySelector('[data-lf-topbar]');
        const rail = document.querySelector('[data-lf-rail]');
        const thread = document.querySelector('[data-lf-thread]');
        const r = (el) => { if (!el) return null; const b = el.getBoundingClientRect(); return { l: b.left, r: b.right, w: b.width }; };
        return {
          wrapOverflow: wrap ? wrap.scrollWidth - wrap.clientWidth : -1,
          homeOverflow: home ? home.scrollWidth - home.clientWidth : -1,
          topbarOverflow: topbar ? topbar.scrollWidth - topbar.clientWidth : -1,
          rail: r(rail), thread: r(thread), innerWidth: window.innerWidth
        };
      });
      assert(info.wrapOverflow <= 1, `home@${width}: thread column does not scroll sideways: ${JSON.stringify(info)}`);
      assert(info.homeOverflow <= 1, `home@${width}: home grid fits: ${JSON.stringify(info)}`);
      assert(info.topbarOverflow <= 1, `home@${width}: topbar fits: ${JSON.stringify(info)}`);
      assert(info.rail !== null && info.rail.r <= info.innerWidth + 1, `home@${width}: rail inside viewport`);
      assert(info.thread !== null && info.thread.l >= info.rail.r - 1 && info.thread.r <= info.innerWidth + 1, `home@${width}: thread inside the main column: ${JSON.stringify(info)}`);
      assert(info.thread.w <= 1080 + 1, `home@${width}: thread column is capped at 1080px: ${JSON.stringify(info)}`);
      if (width === 1878) assert(info.thread.w >= 1000, `home@1878: thread column uses the wider cap: ${JSON.stringify(info)}`);
      evidence.widths.push({ width, info });
      if (width === 1600) await shot(page, evidenceDir, 'layout-home-1600.png');
      if (width === 390) await shot(page, evidenceDir, 'layout-home-390.png');
    }
    // Settings tabs at desktop + phone, then the overlay at desktop + narrow.
    await page.setViewportSize({ width: 1600, height: 896 });
    await page.click('[data-lf-rail-btn="settings"]');
    await waitFor(async () => (await page.locator('[data-lf-settings="true"]').count()) === 1, { label: 'settings at 1600' });
    for (const tab of ['access', 'update', 'devices', 'advanced']) {
      await page.click(`[data-lf-settings-tab="${tab}"]`);
      await waitFor(async () => (await page.locator(`[data-lf-settings-panel="${tab}"]`).count()) === 1, { label: `settings ${tab}` });
      await settle(page);
      await noHorizontalOverflow(page, `settings-${tab}@1600`, { allowHeight: true });
      const wrapOverflow = await page.evaluate(() => { const w = document.querySelector('.ds-wrap'); return w ? w.scrollWidth - w.clientWidth : -1; });
      assert(wrapOverflow <= 1, `settings-${tab}@1600: settings column fits (${wrapOverflow})`);
    }
    await page.setViewportSize({ width: 390, height: 844 });
    for (const tab of ['access', 'update', 'devices', 'advanced']) {
      await page.click(`[data-lf-settings-tab="${tab}"]`);
      await waitFor(async () => (await page.locator(`[data-lf-settings-panel="${tab}"]`).count()) === 1, { label: `settings ${tab}@390` });
      await settle(page);
      await noHorizontalOverflow(page, `settings-${tab}@390`, { allowHeight: true });
      if (tab === 'access') await shot(page, evidenceDir, 'layout-settings-access-390.png');
    }
    await page.setViewportSize({ width: 1600, height: 896 });
    // The retained 2.2.14 workbench opens only from Advanced (debug); check it fits at 1600 and 390.
    await page.click('[data-lf-settings-tab="advanced"]');
    await waitFor(async () => (await page.locator('[data-lf-open-legacy-workbench]').count()) === 1, { label: 'legacy entry at 1600' });
    await page.click('[data-lf-open-legacy-workbench]');
    await waitFor(async () => (await page.locator('[data-lf-live-card]').count()) === 3, { label: 'overlay at 1600' });
    await settle(page);
    await noHorizontalOverflow(page, 'overlay@1600', { allowHeight: true });
    const overlayFit = await page.evaluate(() => { const b = document.querySelector('.dh-live-body'); const o = document.querySelector('[data-lf-overlay]'); return { body: b ? b.scrollWidth - b.clientWidth : -1, overlay: o ? o.scrollWidth - o.clientWidth : -1 }; });
    assert(overlayFit.body <= 1 && overlayFit.overlay <= 1, `overlay@1600 fits: ${JSON.stringify(overlayFit)}`);
    await noClippedBoxes(page, '[data-lf-overlay]', 'overlay@1600');
    await shot(page, evidenceDir, 'layout-overlay-1600.png');
    for (const width of [980, 760, 390]) {
      await page.setViewportSize({ width, height: width <= 760 ? 844 : 896 });
      await settle(page);
      await noHorizontalOverflow(page, `overlay@${width}`, { allowHeight: true });
      await noClippedBoxes(page, '[data-lf-overlay]', `overlay@${width}`);
      await noOverflowingContent(page, '[data-lf-overlay]', `overlay@${width}`);
      if (process.env.DEBUG_OVERLAY) {
        const dump = await page.evaluate(() => {
          const root = document.querySelector('[data-lf-overlay]');
          if (!root) return null;
          const boxes = [...root.querySelectorAll('*')].map((el) => {
            const r = el.getBoundingClientRect();
            return { tag: el.tagName.toLowerCase(), cls: String(el.className?.baseVal ?? el.className ?? '').slice(0, 50), l: Math.round(r.left), r: Math.round(r.right), w: Math.round(r.width), sw: el.scrollWidth, cw: el.clientWidth };
          }).filter((b) => b.r > window.innerWidth || b.l < 0 || b.sw > b.cw + 2).slice(0, 60);
          return { vw: window.innerWidth, boxes };
        });
        console.log('DEBUG_OVERLAY', width, JSON.stringify(dump));
      }
      const fit = await page.evaluate(() => { const b = document.querySelector('.dh-live-body'); return b ? b.scrollWidth - b.clientWidth : -1; });
      assert(fit <= 1, `overlay@${width}: live workbench body fits (${fit})`);
    }
    await page.setViewportSize({ width: 390, height: 844 });
    await settle(page);
    await shot(page, evidenceDir, 'layout-overlay-390.png');
    evidence.shots = ['layout-home-1600.png', 'layout-home-390.png', 'layout-settings-access-390.png', 'layout-overlay-1600.png', 'layout-overlay-390.png'];
    return evidence;
  } finally {
    await context.close();
    await fixture.close();
  }
}

async function runAccessLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true, role: 'admin', scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(async () => (await page.locator('[data-lf-thread]').count()) === 1, { label: 'access home' });
    await page.click('[data-lf-rail-btn="settings"]');
    await waitFor(async () => (await page.locator('[data-lf-invite-access]').count()) === 1, { label: 'AI access panel' });
    assertEqual(new URL(page.url()).hash, '#settings/access', 'settings opens on AI 接入');
    assertEqual(await page.locator('[data-lf-ai-access] input, [data-lf-ai-access] textarea, [data-lf-ai-access] select').count(), 0, 'no input on the one-button page');
    await waitFor(async () => (await page.locator('[data-lf-ai-clients] [data-lf-ai-client]').count()) >= 2, { label: 'connected AI list' });
    const initialClients = await page.locator('[data-lf-ai-clients] [data-lf-ai-client]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-ai-client')));
    assert(initialClients.includes('install') && initialClients.includes('token:tok1'), `initial rows: ${initialClients.join(',')}`);
    const listText = await page.locator('[data-lf-ai-list]').innerText();
    for (const needle of ['本机 AI', 'laptop-agent', '仅这台电脑', '2 台电脑', '长期有效', '可操作']) {
      assert(listText.includes(needle), `list copy ${needle}: ${listText.replace(/\n/g, ' | ')}`);
    }
    assert(!/fleet_token|install_token|Offline|Standard tools/.test(listText), 'list has no token-kind or Offline labels');
    assertEqual(await page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open), false, 'advanced closed by default');
    await settle(page);
    await shot(page, evidenceDir, 'access-list.png');

    // One click: mint AI 1 (this machine, long-lived, operating), auto-copy one code and show its QR.
    await page.click('[data-lf-ai-connect]');
    await waitFor(async () => (await page.locator('[data-lf-ai-connect-status]').getAttribute('data-lf-ai-connect-status')) === 'copied', { label: 'connect copied' });
    const mintBodies = state.tokenMintBodies ?? [];
    assertEqual(mintBodies.length, 1, 'one mint request');
    const first = mintBodies[0];
    assertEqual(first.name, 'AI 1', 'auto-generated name');
    assertEqual(JSON.stringify(first.device_ids), JSON.stringify([DEVICE_ID]), 'connection scope is this device only');
    assertEqual(first.allow_destructive, true, 'default connection may operate');
    assertEqual(first.expires_in_s, undefined, 'default connection has no expiry');
    assertEqual(first.tools, undefined, 'default connection keeps the default tool scope');
    const connectionCode = await page.evaluate(() => navigator.clipboard.readText());
    for (const needle of [
      'summrise://connect?',
      `endpoint / 地址: ${fixture.base}/mcp/all`,
      'token / 令牌: fleet-token-tok2-secret',
      'client id / 客户端 ID: ai-tok2',
      'client name / 客户端名称: AI 1',
      'permission / 权限: may view and operate this computer',
      'expiry / 期限: until disconnected'
    ]) assert(connectionCode.includes(needle), `connection code ${needle}: ${connectionCode.replace(/\n/g, ' | ').slice(0, 500)}`);
    assertEqual((await page.locator('body').innerText()).includes('fleet-token-tok2-secret'), false, 'connection token never rendered inline');
    const mainQr = page.locator('[data-lf-ai-connect-qr]');
    await waitFor(async () => (await mainQr.count()) === 1, { label: 'default QR shown' });
    const mainQrSrc = await mainQr.getAttribute('src');
    assert((mainQrSrc ?? '').startsWith('data:image/svg+xml;charset=utf-8,'), `default QR is an inline SVG: ${(mainQrSrc ?? '').slice(0, 40)}`);
    const mainQrSvg = decodeURIComponent((mainQrSrc ?? '').replace('data:image/svg+xml;charset=utf-8,', ''));
    assert(mainQrSvg.includes('<svg ') && mainQrSvg.includes('<path d="M'), 'default QR SVG has a matrix');
    const mainQrBox = await mainQr.boundingBox();
    assert(mainQrBox !== null && mainQrBox.width >= 150 && mainQrBox.height >= 150, `default QR is laid out: ${JSON.stringify(mainQrBox)}`);
    await waitFor(async () => (await page.locator('[data-lf-ai-client="token:tok2"]').count()) === 1, { label: 'minted connection listed' });
    assert((await page.locator('[data-lf-ai-client="token:tok2"]').innerText()).includes('等待连接'), 'fresh connection waits for its AI');
    await settle(page);
    await shot(page, evidenceDir, 'access-connected.png');

    // Advanced: the temporary/read-only exception plus manual facts and help, without a name input.
    await page.click('[data-lf-ai-advanced] > summary');
    await waitFor(async () => page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open), { label: 'advanced opens' });
    await page.click('[data-lf-ai-temp-mint]');
    await waitFor(async () => (await page.locator('[data-lf-ai-temp-result]').count()) === 1, { label: 'temporary result' });
    const tempBodies = state.tokenMintBodies ?? [];
    assertEqual(tempBodies.length, 2, 'second mint request');
    const tempBody = tempBodies[1];
    assertEqual(tempBody.name, 'AI 2', 'temporary auto name');
    assertEqual(JSON.stringify(tempBody.device_ids), JSON.stringify([DEVICE_ID]), 'temporary scope is this device only');
    assertEqual(tempBody.allow_destructive, false, 'temporary is read-only');
    assertEqual(tempBody.expires_in_s, 1800, 'temporary TTL is 30 minutes');
    assert(Array.isArray(tempBody.tools) && tempBody.tools.includes('task.begin') && tempBody.tools.includes('runs.exec'), 'temporary carries the pinned core tools');
    assert(!tempBody.tools.includes('plugins.add') && !tempBody.tools.includes('txn.begin'), 'temporary excludes operator-only and internal tools');
    const tempCode = await page.evaluate(() => navigator.clipboard.readText());
    for (const needle of ['summrise://connect?', 'token / 令牌: fleet-token-tok3-secret', 'permission / 权限: view only', 'expiry / 期限: 30 minutes', 'client name / 客户端名称: AI 2']) {
      assert(tempCode.includes(needle), `temporary code ${needle}: ${tempCode.replace(/\n/g, ' | ').slice(0, 500)}`);
    }
    assertEqual(await page.locator('[data-lf-ai-temp-status]').getAttribute('data-lf-ai-temp-status'), 'copied', 'temporary auto-copied');
    assertEqual((await page.locator('body').innerText()).includes('fleet-token-tok3-secret'), false, 'temporary token never rendered inline');
    const tempQr = page.locator('[data-lf-ai-temp-qr]');
    await waitFor(async () => (await tempQr.count()) === 1, { label: 'temporary QR shown' });
    const tempQrSrc = await tempQr.getAttribute('src');
    assert((tempQrSrc ?? '').startsWith('data:image/svg+xml;charset=utf-8,'), 'temporary QR is an inline SVG');
    await waitFor(async () => (await page.locator('[data-lf-ai-client="token:tok3"]').count()) === 1, { label: 'temporary connection listed' });
    const tempRowText = await page.locator('[data-lf-ai-client="token:tok3"]').innerText();
    for (const needle of ['AI 2', '等待连接', '仅这台电脑', '30 分钟内有效', '只读']) assert(tempRowText.includes(needle), `temporary row ${needle}: ${tempRowText}`);
    const advancedText = await page.locator('[data-lf-ai-advanced]').innerText();
    for (const needle of ['临时只读连接', '手动配置 MCP', '审批与急停说明', 'Stop AI Work', '连接码只显示一次', '群组策略变更']) {
      assert(advancedText.includes(needle), `advanced copy ${needle}`);
    }
    assertEqual((await page.locator('[data-lf-ai-group-endpoint]').textContent()) ?? '', `${fixture.base}/mcp/all`, 'manual group endpoint');
    assertEqual((await page.locator('[data-lf-ai-local-endpoint]').textContent()) ?? '', `${fixture.base}/mcp`, 'manual local endpoint');
    assertEqual(await page.locator('[data-lf-access-section="policy"], [data-lf-policy], [data-lf-policy-save]').count(), 0, 'no approval policy UI');
    assertEqual(await page.locator('[data-lf-policy]').count(), 0, 'no policy editor');
    assert(!/允许一次|拒绝/.test(await page.locator('[data-lf-settings-panel="access"]').innerText()), 'no approval controls in AI access');
    await assertNoHumanControls(page, state, 'access');
    await noHorizontalOverflow(page, 'access 1600');
    await settle(page);
    await shot(page, evidenceDir, 'access-temp.png');
    await page.click('[data-lf-ai-advanced] > summary');
    await waitFor(async () => !(await page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open)), { label: 'advanced closes' });

    // Disconnect the minted AI 1: inline confirmation, one DELETE, the main card returns to Connect.
    await page.click('[data-lf-ai-client="token:tok2"] [data-lf-ai-client-disconnect]');
    await waitFor(async () => (await page.locator('[data-lf-ai-confirm]').count()) === 1, { label: 'fleet confirmation' });
    const confirmText = await page.locator('[data-lf-ai-confirm]').innerText();
    assert(confirmText.includes('这个 AI 不能再访问这台电脑'), `fleet confirmation: ${confirmText}`);
    assertEqual(state.requests.filter((r) => r.method === 'DELETE').length, 0, 'no revoke before confirmation');
    await page.click('[data-lf-ai-confirm-disconnect]');
    await waitFor(async () => state.requests.some((r) => r.method === 'DELETE' && r.path === '/api/group/tokens/tok2'), { label: 'fleet revoke DELETE' });
    await waitFor(async () => (await page.locator('[data-lf-ai-client="token:tok2"]').count()) === 0, { label: 'revoked fleet row removed' });
    assertEqual(await page.locator('[data-lf-ai-connect-result]').count(), 0, 'main result clears with its connection');
    assertEqual(await page.locator('[data-lf-ai-connect]').count(), 1, 'Connect AI returns');
    assertEqual(await page.locator('[data-lf-ai-client="token:tok1"]').count(), 1, 'other fleet token remains');
    assertEqual(await page.locator('[data-lf-ai-client="token:tok3"]').count(), 1, 'temporary token remains');

    // Disconnect 本机 AI: rotate the install token, no fleet DELETE.
    await page.click('[data-lf-ai-client="install"] [data-lf-ai-client-disconnect]');
    await waitFor(async () => (await page.locator('[data-lf-ai-confirm]').count()) === 1, { label: 'install confirmation' });
    assert((await page.locator('[data-lf-ai-confirm]').innerText()).includes('本机凭证'), 'install confirmation explains the local credential');
    await page.click('[data-lf-ai-confirm-disconnect]');
    await waitFor(async () => (await page.locator('[data-lf-ai-client="install"]').count()) === 0, { label: 'install row removed after rotation' });
    assertEqual(state.installRotations, 1, 'one install-token rotation');
    assertEqual(state.installToken, 'install-token-rotated-1-secret', 'install token changed');
    assertEqual(state.requests.filter((r) => r.method === 'DELETE').length, 1, 'install disconnect did not revoke a fleet token');
    await settle(page);
    await shot(page, evidenceDir, 'access-after-disconnect.png');
    assertEqual(external.length, 0, 'no external requests');
    assertEqual(consoleErrors.filter((line) => !/favicon/.test(line)).length, 0, `console errors: ${consoleErrors.join(' | ')}`);
    evidence.connections = { defaultName: 'AI 1', temporaryName: 'AI 2', installRotations: state.installRotations };
    evidence.shots = ['access-list.png', 'access-connected.png', 'access-temp.png', 'access-after-disconnect.png'];
    return evidence;
  } finally {
    await context.close();
    await fixture.close();
  }
}

async function runUpdateLeg(browser, html, evidenceDir) {
  const evidence = {};
  // ── rollback with a restart-interrupted response: "正在切换，随后刷新" then the new version ──
  {
    const state = createState({ joined: false });
    state.rollbackDrop = true;
    const fixture = await startFixture(state, html);
    const { context, page, external } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      // Chromium's transport retries a POST whose connection drops before any response byte; the
      // page itself issues one rollback fetch. Count page-initiated requests, not server hits.
      let rollbackFetches = 0;
      page.on('request', (r) => { if (r.method() === 'POST' && r.url().endsWith('/api/local/update/rollback')) rollbackFetches += 1; });
      await goto(page, fixture.base);
      await waitFor(async () => (await page.locator('[data-lf-home="true"]').count()) === 1, { label: 'update home' });
      await page.click('[data-lf-rail-btn="settings"]');
      await page.click('[data-lf-settings-tab="update"]');
      await waitFor(async () => (await page.locator('[data-lf-update-current]').count()) === 1, { label: 'update current' });
      await waitFor(async () => (await page.locator('[data-lf-update-current]').innerText()) === RELEASE, { label: 'current version' });
      assertEqual(await page.locator('[data-lf-update-previous]').innerText(), '2.2.7', 'previous version');
      // Restart lives on the Update tab now, with an explicit confirmation step.
      assertEqual(await page.locator('[data-lf-update-restart]').count(), 1, 'restart control on the Update tab');
      assertEqual(await page.locator('[data-lf-update-restart-panel]').count(), 0, 'restart needs a confirmation click');
      const button = page.locator('[data-lf-update-rollback]');
      assertEqual(await button.innerText(), '恢复到上一版', 'rollback button label');
      assertEqual(await button.isDisabled(), false, 'rollback enabled when a previous version exists');
      assert((await page.locator('[data-lf-update]').innerText()).includes('canary'), 'channel shown');
      assert((await page.locator('[data-lf-update]').innerText()).includes('上一版仍在，可恢复到'), 'previous-version kept copy');
      await settle(page);
      await shot(page, evidenceDir, 'settings-update.png');

      await button.click();
      // Restoring is destructive: the first click only opens the warning; nothing is posted yet,
      // focus defaults to Cancel, and the confirm button is the reserved warning fill.
      assertEqual(await page.locator('[data-lf-update-rollback-panel]').count(), 1, 'rollback asks before switching');
      assertEqual(await page.locator('[data-lf-update-rollback-confirm]').count(), 1, 'rollback confirm shown');
      const rollbackWarning = await page.locator('[data-lf-update-rollback-warning]').innerText();
      for (const needle of ['2.2.7', '重启桌面应用', '中断', 'AI 任务不会自动重跑']) assert(rollbackWarning.includes(needle), `rollback warning ${needle}: ${rollbackWarning}`);
      assertEqual(state.rollbackPosts ?? 0, 0, 'no rollback POST before confirmation');
      assertEqual(
        await page.evaluate(() => document.activeElement?.getAttribute('data-lf-update-rollback-cancel')),
        'true',
        'rollback defaults focus to Cancel'
      );
      await settle(page);
      await shot(page, evidenceDir, 'settings-update-rollback-confirm.png');
      await page.click('[data-lf-update-rollback-confirm]');
      await waitFor(async () => await button.isDisabled(), { label: 'rollback disabled while handing off', timeoutMs: 3000 });
      // The dropped response is treated as "switching", never as a failed rollback; the page re-checks.
      await waitFor(async () => (await page.locator('[data-lf-update-current]').innerText()) === '2.2.7', { label: 're-checked new version', timeoutMs: 15000 });
      await waitFor(async () => (await page.locator('[data-lf-update-message]').getAttribute('data-lf-update-message')) === 'done', { label: 'rollback done message', timeoutMs: 15000 });
      const message = await page.locator('[data-lf-update-message]').innerText();
      assert(message.includes('已切换到 2.2.7'), `rollback done copy: ${message}`);
      // After the switch the API can report the version just switched to as `previous`; the page
      // must not offer "restore 2.2.7" while it is already on 2.2.7.
      assertEqual(await page.locator('[data-lf-update-rollback]').count(), 0, 'no restore button once on the recorded previous version');
      assertEqual(await page.locator('[data-lf-update-reason]').getAttribute('data-lf-update-reason'), 'same_version', 'same-version reason');
      assert((await page.locator('[data-lf-update-section="rollback"]').innerText()).includes('当前已经是记录中的上一版'), 'same-version explanation');
      assertEqual(await page.locator('[data-lf-update-error]').count(), 0, 'a dropped response is not shown as a failed rollback');
      assertEqual(rollbackFetches, 1, 'one rollback POST from the page');
      assert(state.rollbackPosts >= 1, `the fixture received the rollback POST (server hits include transport retries: ${state.rollbackPosts})`);
      assertEqual(operatorWriteRequests(state).length, 0, 'no operator writes on the update page');
      await settle(page);
      await shot(page, evidenceDir, 'settings-update-switched.png');
      // 检查更新 requests POST /api/panel/update and re-reads the panel state.
      await page.click('[data-lf-update-check]');
      await waitFor(async () => state.updateRequests >= 1, { label: 'update check requested' });
      // The request is form-encoded (the fixture refuses JSON with 415) and the page waits for the
      // scheduler to record the check instead of claiming a result straight after the POST.
      await waitFor(
        async () => (await page.locator('[data-lf-update-check-message]').innerText().catch(() => '')).includes('本机已开始检查'),
        { label: 'check recorded message', timeoutMs: 15000 }
      );
      assert((await page.locator('[data-lf-update-check-message]').innerText()).includes('当前更新状态'), 'check message names the current status');
      assertEqual(state.updateRequests, 1, 'one manual check request');
      await assertNoHumanControls(page, state, 'update');
      assertEqual(external.length, 0, 'no external requests');
      evidence.rollback = { done: message, pagePosts: rollbackFetches, serverHits: state.rollbackPosts, transport: 'dropped connection; Chromium retries ride the same fetch' };
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  // ── no previous version: one honest line, no empty row/button; no POST ─────────────────────
  {
    const state = createState({ joined: false });
    state.updatePrevious = null;
    const fixture = await startFixture(state, html);
    const { context, page } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
    try {
      await goto(page, fixture.base, '#settings/update');
      await waitFor(async () => (await page.locator('[data-lf-update-current]').count()) === 1, { label: 'no-previous update' });
      await waitFor(async () => (await page.locator('[data-lf-update-current]').innerText()) === RELEASE, { label: 'no-previous current' });
      assertEqual(await page.locator('[data-lf-update-previous]').count(), 0, 'no empty previous-version row');
      assertEqual(await page.locator('[data-lf-update-rollback]').count(), 0, 'no disabled rollback button without a previous version');
      assertEqual(await page.locator('[data-lf-update-reason]').getAttribute('data-lf-update-reason'), 'no_previous_version', 'reason code');
      assert((await page.locator('[data-lf-update-section="rollback"]').innerText()).includes('没有可恢复的上一版'), 'honest no-previous reason copy');
      assertEqual(state.rollbackPosts ?? 0, 0, 'no rollback POST when disabled');
      await settle(page);
      await shot(page, evidenceDir, 'settings-update-no-previous.png');
      evidence.noPrevious = true;
    } finally {
      await context.close();
      await fixture.close();
    }
  }
  evidence.shots = ['settings-update.png', 'settings-update-rollback-confirm.png', 'settings-update-switched.png', 'settings-update-no-previous.png'];
  return evidence;
}

async function runDevicesLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true, role: 'admin', scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(async () => (await page.locator('[data-lf-thread]').count()) === 1, { label: 'devices home' });
    await page.click('[data-lf-rail-btn="settings"]');
    await page.click('[data-lf-settings-tab="devices"]');
    await waitFor(async () => (await page.locator('[data-lf-group-card]').count()) === 1, { label: 'devices tab' });
    assertEqual(new URL(page.url()).hash, '#settings/devices', 'devices hash');
    // Machine card first level: name and app version only; IDs and paths fold behind details.
    assertEqual(await page.locator('[data-lf-device-name]').innerText(), HOSTNAME, 'device name');
    assertEqual(await page.locator('[data-lf-device-version]').innerText(), RELEASE, 'app version');
    assertEqual(await page.locator('[data-lf-device-id]').evaluate((el) => el.checkVisibility ? el.checkVisibility() : el.offsetParent !== null), false, 'device id folded');
    assertEqual(await page.locator('[data-lf-device-data-dir]').evaluate((el) => el.checkVisibility ? el.checkVisibility() : el.offsetParent !== null), false, 'data directory folded');
    // Joined group: read-only overview / machines / activity, plus group management.
    assert((await page.locator('[data-lf-group-card]').innerText()).includes(GROUP_NAME), 'group name');
    assertEqual(await page.locator('[data-lf-fleet-page]').getAttribute('data-lf-fleet-page'), 'overview', 'group overview default');
    await waitFor(async () => (await page.locator(`[data-lf-overview-machine="${OTHER_ID}"]`).count()) === 1, { label: 'group overview machines' });
    assert((await page.locator('[data-lf-overview-machine]').count()) === 3, 'three machines in overview');
    const groupCardText = await page.locator('[data-lf-group-card]').innerText();
    assert(groupCardText.includes('在同一个群组里') && groupCardText.includes('只读查看'), 'group copy is plain read-only copy');
    assert(groupCardText.includes('屏幕右下角任务栏的 Summrise 图标') && !groupCardText.includes('scripts/operator-stop'), 'group copy names the tray stop path and hides scripts');
    assert(!/暂停、接管、确认与结束任务只在任务所在机器的本机页面/.test(groupCardText), 'no stale local-page pause/takeover copy');
    // First level keeps online machines + my role; group details fold ID/status/anchor.
    assertEqual(await page.locator('[data-lf-group-stats] [data-lf-group-stat]').count(), 2, 'two first-level group stats');
    assertEqual(await page.locator('[data-lf-group-details]').evaluate((el) => el.open), false, 'group details closed by default');
    await settle(page);
    await shot(page, evidenceDir, 'settings-devices-overview.png');
    await page.click('[data-lf-group-details] > summary');
    await waitFor(async () => page.locator('[data-lf-group-details]').evaluate((el) => el.open), { label: 'group details open' });
    const detailsText = await page.locator('[data-lf-group-details]').innerText();
    assert(detailsText.includes(GROUP_ID) && detailsText.includes('恢复锚点'), 'group details carry the ID and anchor');
    assertEqual(await page.locator('[data-lf-group-anchor-stat]').innerText(), '公钥已配置', 'anchor state names the public key, not offline storage');
    assert(detailsText.includes('日常管理员变更') && detailsText.includes('不需要锚点'), 'anchor note explains when recovery is actually needed');
    await settle(page);
    await shot(page, evidenceDir, 'settings-devices-overview-details.png');
    await page.click('[data-lf-group-details] > summary');
    await waitFor(async () => !(await page.locator('[data-lf-group-details]').evaluate((el) => el.open)), { label: 'group details closed' });
    await page.click('[data-lf-group-subtab="machines"]');
    await waitFor(async () => (await page.locator(`[data-lf-machine-row="${OTHER_ID}"]`).count()) === 1, { label: 'group machines page' });
    assertEqual(await page.locator('[data-lf-fleet-page]').getAttribute('data-lf-fleet-page'), 'machines', 'machines sub-page');
    await settle(page);
    await shot(page, evidenceDir, 'settings-devices-machines.png');
    await page.click('[data-lf-group-subtab="activity"]');
    await waitFor(async () => (await page.locator('[data-lf-activity-row]').count()) >= 1, { label: 'group activity rows' });
    assertEqual(await page.locator('[data-lf-fleet-page]').getAttribute('data-lf-fleet-page'), 'activity', 'activity sub-page');
    await settle(page);
    await shot(page, evidenceDir, 'settings-devices-activity.png');

    // Group management panel: name/role/members first; technical facts and low-frequency actions fold.
    await page.click('[data-lf-page-group-manage]');
    await waitFor(async () => (await page.locator('[data-lf-group-panel]').count()) === 1, { label: 'group panel' });
    assertEqual(await page.locator('[data-lf-panel-details]').evaluate((el) => el.open), false, 'panel technical details closed by default');
    assertEqual(await page.locator('[data-lf-panel-more-actions]').evaluate((el) => el.open), false, 'panel more-actions closed by default');
    const panelFirst = await page.locator('[data-lf-group-panel]').innerText();
    assert(panelFirst.includes(GROUP_NAME), 'group panel name');
    assert(panelFirst.includes('管理员'), 'group panel role/admins');
    assert(!panelFirst.includes(GROUP_ID), 'group ID folded on the panel first level');
    assert(!panelFirst.includes(OTHER_ID), 'group panel never shows raw device ids');
    await settle(page);
    await shot(page, evidenceDir, 'group-panel.png');
    await page.click('[data-lf-panel-details] > summary');
    await waitFor(async () => page.locator('[data-lf-panel-details]').evaluate((el) => el.open), { label: 'panel details open' });
    const panelText = await page.locator('[data-lf-group-panel]').innerText();
    assert(panelText.includes(GROUP_ID), 'group panel id');
    assert(panelText.includes('MCP 端点'), 'group panel endpoints');
    assert(!panelText.includes(OTHER_ID), 'group panel never shows raw device ids');
    await settle(page);
    await shot(page, evidenceDir, 'group-panel-details.png');
    await page.click('[data-lf-panel-details] > summary');
    await waitFor(async () => !(await page.locator('[data-lf-panel-details]').evaluate((el) => el.open)), { label: 'panel details closed' });
    assertEqual(await page.locator('[data-lf-admin-actions]').getAttribute('data-lf-admin-actions'), 'true', 'admin actions visible for admin');
    // The admin co-sign rule stays visible in the panel's pending-changes view.
    await page.click('[data-lf-group-proposals]');
    await waitFor(async () => (await page.locator('[data-lf-group-panel]').innerText()).includes('共同签署'), { label: 'group panel co-sign copy' });
    await page.click('[data-lf-group-close]');
    await waitFor(async () => (await page.locator('[data-lf-group-panel]').count()) === 0, { label: 'group panel closed' });

    // Open a remote group machine from the overview: its thread is read-only observation.
    await page.click('[data-lf-group-subtab="overview"]');
    await waitFor(async () => (await page.locator(`[data-lf-overview-open="${OTHER_ID}"]`).count()) === 1, { label: 'open remote machine' });
    await page.click(`[data-lf-overview-open="${OTHER_ID}"]`);
    await waitFor(async () => new URL(page.url()).hash === '#home', { label: 'remote machine opens home' });
    await waitFor(async () => (await page.locator('[data-lf-thread-task="task-remote-1"]').count()) === 1, { label: 'remote read-only thread' });
    assert((await page.locator('[data-lf-machine-text]').innerText()).includes(OTHER_NAME), 'topbar shows the remote machine');
    assertEqual(await page.locator('[data-lf-machine-kicker]').innerText(), '群组', 'remote machine kicker names the group, not 本机');
    const remoteStatus = await page.locator('[data-lf-home-status]').innerText();
    assert(remoteStatus.includes('只读观察'), `remote topbar is read-only observation: ${remoteStatus}`);
    assert(!remoteStatus.includes('AI 正在操作'), `remote topbar never claims local AI activity: ${remoteStatus}`);
    const remoteMeta = await page.locator('[data-lf-thread-meta]').innerText();
    assert(remoteMeta.includes(`群组 · ${OTHER_NAME}`), `remote thread source: ${remoteMeta}`);
    assert(remoteMeta.includes('客户端 remote-agent 2.0'), 'remote client');
    const remoteNote = await page.locator('[data-lf-readonly-note]').innerText();
    assert(remoteNote.includes('只能只读查看') && remoteNote.includes('屏幕右下角任务栏的 Summrise 图标') && !remoteNote.includes('scripts/operator-stop'), `remote read-only note: ${remoteNote}`);
    // The remote running task gets the read-only live card from the group observation stream,
    // and its stop instruction names that computer instead of pretending this page can stop it.
    await waitFor(async () => (await page.locator('[data-lf-live-display]').count()) === 1, { label: 'remote live card' });
    assertEqual(await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-kind'), 'terminal', 'remote live card follows the remote running call');
    assertEqual(await page.locator('[data-lf-live-display]').getAttribute('data-lf-live-badge'), 'live', 'remote live card badge');
    assert((await page.locator('[data-lf-live-action]').innerText()).includes('AI 正在：查看远程终端'), 'remote live action line');
    assert((await page.locator('[data-lf-live-display]').innerText()).includes('任务所在电脑上'), 'remote live card points stop at that computer');
    assert(!(await page.locator('[data-lf-live-display]').innerText()).includes('停止 AI：'), 'remote live card has no local stop instruction');
    await page.click('[data-lf-live-display] [data-lf-live-expand]');
    await waitFor(async () => (await page.locator('[data-lf-live-panel]').count()) === 1, { label: 'remote live panel open' });
    const remotePanelText = await page.locator('[data-lf-live-panel]').innerText();
    assert(remotePanelText.includes('不能暂停或结束远程任务'), 'remote live panel is explicitly read-only');
    assert(remotePanelText.includes('任务所在电脑上'), 'remote live panel points stop at that computer');
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-live-overlay]').count()) === 0, { label: 'remote live panel closed' });
    await waitFor(async () => (await page.locator('[data-lf-thread-entry="tr-r2"] [data-lf-thread-output]').count()) === 1, { label: 'remote terminal output' });
    assert((await page.locator('[data-lf-thread-entry="tr-r2"] [data-lf-thread-output]').innerText()).includes('git status'), 'remote terminal text');
    await waitFor(async () => (await page.locator('[data-lf-thread-entry="tr-r3"] [data-lf-thread-image]').count()) === 1, { label: 'remote browser screenshot' });
    await page.click('[data-lf-thread-entry="tr-r3"] [data-lf-thread-image]');
    await waitFor(async () => (await page.locator('[data-lf-thread-image-large]').count()) === 1, { label: 'screenshot lightbox' });
    assertEqual(await page.evaluate(() => document.activeElement?.tagName), 'BUTTON', 'lightbox opens on its Close button');
    await page.keyboard.press('Tab');
    assertEqual(await page.evaluate(() => Boolean(document.activeElement?.closest('[data-lf-thread-image-large]'))), true, 'lightbox traps Tab');
    await page.keyboard.press('Shift+Tab');
    assertEqual(await page.evaluate(() => Boolean(document.activeElement?.closest('[data-lf-thread-image-large]'))), true, 'lightbox traps Shift+Tab');
    await page.keyboard.press('Escape');
    await waitFor(async () => (await page.locator('[data-lf-thread-image-large]').count()) === 0, { label: 'screenshot lightbox closed' });
    assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-thread-image')), 'tr-r3', 'lightbox restores focus to the thumbnail');
    await assertNoHumanControls(page, state, 'remote thread');
    assert(state.requests.some((r) => r.path === '/api/group/observe'), 'remote observe stream used');
    await scrollThreadTop(page);
    await settle(page);
    await shot(page, evidenceDir, 'home-remote-readonly.png');

    // Remote machine in settings: read-only notice + open-thread button.
    await page.click('[data-lf-rail-btn="settings"]');
    await page.click('[data-lf-settings-tab="devices"]');
    await waitFor(async () => (await page.locator('[data-lf-machine-remote-notice]').count()) === 1, { label: 'remote read-only notice' });
    assert((await page.locator('[data-lf-machine-remote-notice]').innerText()).includes('这是群组里的远端机器'), 'remote notice heading');
    await page.click('[data-lf-remote-open-thread]');
    await waitFor(async () => (await page.locator('[data-lf-thread-task="task-remote-1"]').count()) === 1, { label: 'remote thread reopened' });
    // Back to this machine.
    await page.selectOption('[data-lf-machine-selector]', 'this');
    await waitFor(async () => (await page.locator('[data-lf-thread-task="' + MAIN_ID + '"]').count()) === 1, { label: 'local thread after selector' });

    // 高级: tools / plugins / memory / processes / tokens / activity / logs; no policy UI.
    await page.click('[data-lf-rail-btn="settings"]');
    await page.click('[data-lf-settings-tab="advanced"]');
    await waitFor(async () => (await page.locator('[data-lf-advanced="true"]').count()) === 1, { label: 'advanced tab' });
    await waitFor(async () => (await page.locator('[data-lf-machine-tools]').count()) === 1, { label: 'advanced tools page' });
    await waitFor(async () => (await page.locator('[data-lf-tool-row]').count()) >= 1, { label: 'tool catalogue rows' });
    await waitFor(async () => (await page.locator('[data-lf-plugins-card]').count()) === 1, { label: 'plugins card' });
    await waitFor(async () => (await page.locator('[data-lf-memory-card]').count()) === 1, { label: 'memory card' });
    await waitFor(async () => (await page.locator('[data-lf-processes-card]').count()) === 1, { label: 'processes card' });
    const advText = await page.locator('[data-lf-advanced="true"]').innerText();
    for (const needle of ['工具目录', '已安装插件', '长期记忆', '后台进程']) assert(advText.includes(needle), `advanced copy ${needle}`);
    // Connections and tokens have one home in AI 接入; Advanced keeps no second revoke path.
    assert(advText.includes('连接与令牌在「AI 接入」管理'), 'advanced points connections/tokens to AI access');
    assertEqual(await page.locator('[data-lf-tokens-card]').count(), 0, 'advanced has no duplicate token/revoke card');
    // Local log is reachable from the advanced machine page (the 查看本机日志 button opens the dialog).
    await waitFor(async () => (await page.locator('[data-lf-recent-card]').count()) === 1, { label: 'recent operations card' });
    const recentCardText = await page.locator('[data-lf-recent-card]').innerText();
    assert(recentCardText.includes('历史审批'), `approval rows are labelled historical: ${recentCardText.replace(/\n/g, ' | ').slice(0, 300)}`);
    assert(
      recentCardText.includes('当前版本页面没有审批入口') && recentCardText.includes('更早版本或旧式查看器'),
      'recent operations explains where historical approvals come from'
    );
    await page.click('[data-lf-recent-logs]');
    await waitFor(async () => (await page.locator('[data-lf-log-dialog]').count()) === 1, { label: 'local log dialog' });
    await page.click('[data-lf-log-close]');
    await waitFor(async () => (await page.locator('[data-lf-log-dialog]').count()) === 0, { label: 'local log dialog closed' });
    assertEqual(await page.locator('[data-lf-policy], [data-lf-access-section="policy"]').count(), 0, 'no policy UI on the advanced/product path');
    assert(!advText.includes('确认策略'), 'no approval policy copy in advanced');
    await assertNoHumanControls(page, state, 'devices/advanced');
    await noHorizontalOverflow(page, 'advanced 1600', { allowHeight: true });
    await settle(page);
    await shot(page, evidenceDir, 'settings-advanced.png');

    evidence.shots = ['settings-devices-overview.png', 'settings-devices-overview-details.png', 'settings-devices-machines.png', 'settings-devices-activity.png', 'group-panel.png', 'group-panel-details.png', 'home-remote-readonly.png', 'settings-advanced.png'];
    assertEqual(external.length, 0, 'no external requests');
    assertEqual(consoleErrors.filter((line) => !/favicon/.test(line)).length, 0, `console errors: ${consoleErrors.join(' | ')}`);
    return evidence;
  } finally {
    await context.close();
    await fixture.close();
  }
}

async function runEnLeg(browser, html, evidenceDir) {
  const state = createState({ joined: true, scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const { context, page } = await newPage(browser, fixture.base, { onboarded: true, locale: 'en', clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base);
    await waitFor(async () => (await page.locator('[data-lf-thread]').count()) === 1, { label: 'EN thread' });
    await waitFor(async () => (await page.locator('[data-lf-home-status]').getAttribute('data-lf-home-status')) === 'running', { label: 'EN running status' });
    assertEqual(await page.locator('[data-lf-thread-eyebrow]').innerText(), 'AI task', 'EN thread eyebrow');
    const meta = await page.locator('[data-lf-thread-meta]').innerText();
    for (const needle of ['Source This machine AI', 'Client claude-code 1.0']) assert(meta.includes(needle), `EN thread meta ${needle}: ${meta}`);
    const enNote = await page.locator('[data-lf-readonly-note]').innerText();
    for (const needle of ['Read-only', 'AI app', 'DSH', 'right-click the Summrise icon in the taskbar at the lower right of the screen and choose Stop AI Work']) assert(enNote.includes(needle), `EN read-only note ${needle}: ${enNote}`);
    assertEqual(await page.locator('.dh-foot-note').count(), 0, 'EN has no footer read-only record note');
    const railText = await page.locator('[data-lf-rail]').innerText();
    for (const label of ['Workbench', 'Records', 'Settings']) assert(railText.includes(label), `EN rail ${label}`);
    assert((await page.locator('[data-lf-home-status]').innerText()).includes('tasks running'), 'EN status text');
    assert((await page.locator('[data-lf-recent-tasks]').innerText()).includes('4 total'), 'EN recent count');
    const enRecent = await page.locator('[data-lf-recent-tasks]').innerText();
    assert(enRecent.includes('Pick a task to review its record.'), 'EN short tasks foot');
    assert(!enRecent.includes('This page only shows what the AI did.') && !enRecent.includes('Read-only record'), 'EN old read-only tasks copy is gone');
    assert((await page.locator('[data-lf-home-others]').innerText()).includes('3 other tasks running'), 'EN others sentence');
    // Topbar is English apart from the 中文 language button.
    const topbar = (await page.locator('[data-lf-topbar]').innerText()).replace(/中文/g, '');
    assert(!/[\u4e00-\u9fff]/.test(topbar), `EN topbar has no Chinese: ${topbar.replace(/\n/g, ' | ')}`);
    await settle(page);
    await shot(page, evidenceDir, 'en-home.png');
    await page.click('[data-lf-rail-btn="settings"]');
    await waitFor(async () => (await page.locator('[data-lf-settings="true"]').count()) === 1, { label: 'EN settings' });
    const tabs = await page.locator('[data-lf-settings-tab]').evaluateAll((els) => els.map((el) => el.textContent.trim()));
    assertEqual(tabs.join(','), 'AI access,Update,Devices & groups,Advanced', 'EN settings tabs');
    await waitFor(async () => (await page.locator('[data-lf-invite-access]').count()) === 1, { label: 'EN access panel' });
    const accessText = await page.locator('[data-lf-settings-panel="access"]').innerText();
    for (const needle of ['Connect AI', 'AI connections', 'Advanced']) assert(accessText.includes(needle), `EN access ${needle}`);
    await page.click('[data-lf-ai-advanced] > summary');
    await waitFor(async () => page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open), { label: 'EN advanced opens' });
    const advancedText = await page.locator('[data-lf-ai-advanced]').innerText();
    for (const needle of ['Temporary read-only connection', 'Manual MCP setup', 'Approvals and emergency stop']) assert(advancedText.includes(needle), `EN advanced ${needle}`);
    await page.click('[data-lf-ai-advanced] > summary');
    await waitFor(async () => !(await page.locator('[data-lf-ai-advanced]').evaluate((el) => el.open)), { label: 'EN advanced closes' });
    await page.click('[data-lf-settings-tab="update"]');
    await waitFor(async () => (await page.locator('[data-lf-update-current]').count()) === 1, { label: 'EN update tab' });
    await waitFor(async () => (await page.locator('[data-lf-update-previous]').count()) === 1, { label: 'EN previous version' });
    const updateText = await page.locator('[data-lf-settings-panel="update"]').innerText();
    for (const needle of ['Current version', 'Restore previous version', 'Back to the previous version', 'Restart app']) assert(updateText.includes(needle), `EN update ${needle}`);
    await page.click('[data-lf-settings-tab="devices"]');
    await waitFor(async () => (await page.locator('[data-lf-group-card]').count()) === 1, { label: 'EN devices tab' });
    assert((await page.locator('[data-lf-group-card]').innerText()).includes('in this group'), 'EN group copy');
    await page.click('[data-lf-settings-tab="advanced"]');
    await waitFor(async () => (await page.locator('[data-lf-advanced="true"]').count()) === 1, { label: 'EN advanced tab' });
    // Switch back to 中文 and check the shell re-renders in Chinese.
    await page.click('[data-lf-locale="zh"]');
    await waitFor(async () => (await page.locator('[data-lf-rail]').innerText()).includes('工作台'), { label: 'zh rail after switch' });
    await page.click('[data-lf-rail-btn="home"]');
    await waitFor(async () => (await page.locator('[data-lf-thread-eyebrow]').innerText()) === 'AI 任务', { label: 'zh thread after switch' });
    evidence.shots = ['en-home.png'];
    return evidence;
  } finally {
    await context.close();
    await fixture.close();
  }
}

async function runRecordsLeg(browser, html, evidenceDir) {
  const state = createState({ joined: false, scenario: 'empty' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  const evidence = {};
  try {
    await goto(page, fixture.base, '#records');
    await waitFor(async () => (await page.locator('[data-lf-page="records"]').count()) === 1, { label: 'records page' });
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-1"]').count()) === 1 && (await page.locator('[data-lf-records-row="rec-gate-2"]').count()) === 1, { label: 'seeded records' });
    assertEqual(await page.locator('[data-lf-rail] [data-lf-rail-btn]').evaluateAll((els) => els.map((el) => el.getAttribute('data-lf-rail-btn')).join(',')), 'home,records,settings', 'records rail destinations');
    assertEqual(await page.locator('[data-lf-rail] [aria-current="page"]').getAttribute('data-lf-rail-btn'), 'records', 'records rail active');
    assertEqual(new URL(page.url()).hash, '#records', 'records hash');
    assertEqual(await page.locator('[data-lf-rail] [data-lf-rail-loop="running"]').count(), 1, 'rail shows the running-loop marker');
    assert((await page.locator('[data-lf-records-usage]').innerText()).includes('2 / 5,000 条'), 'usage shows active count');
    assert((await page.locator('[data-lf-records-usage]').innerText()).includes('回收站 1 / 200 条'), 'usage shows recycle-bin count');
    assert((await page.locator('[data-lf-records-detail]').innerText()).includes('修复 checkout 布局并验证跳转'), 'first record is open');

    // A running loop is the one page operation that changes device work: the card names progress,
    // Stop is the only control, and no loop-start or sign-off control exists.
    await waitFor(async () => (await page.locator('[data-lf-records-loop="running"]').count()) === 1, { label: 'running loop card' });
    const loopText = await page.locator('[data-lf-records-loop="running"]').innerText();
    for (const needle of ['循环中', '第 2 / 5 次', '失败 0', '最近一次结果']) assert(loopText.includes(needle), `loop card ${needle}: ${loopText}`);
    assertEqual(await page.locator('[data-lf-records-loop="running"] button').count(), 1, 'running loop card has one action');
    assert((await page.locator('[data-lf-records-loop="running"] button').innerText()).includes('停止'), 'running loop card offer Stop');
    const reproText = await page.locator('[data-lf-records-repro="true"]').innerText();
    for (const needle of ['/home/operator/project', 'runs.exec', 'exit_code']) assert(reproText.includes(needle), `repro section ${needle}: ${reproText}`);
    assertEqual(await page.locator('input[type="checkbox"]').count(), 0, 'no sign-off checkboxes');
    const recordsText = await page.locator('[data-lf-page="records"]').innerText();
    for (const forbidden of ['待校对', '已校对', '人工批准', '人工确认', '启用挂机', '开始循环', '让 AI 重跑']) {
      assert(!recordsText.includes(forbidden), `records copy has no ${forbidden}`);
    }
    await settle(page);
    await noHorizontalOverflow(page, 'records 1600', { allowHeight: true });
    await shot(page, evidenceDir, 'records-running.png');

    // Stop the loop from the page: the card goes away, the rail marker clears, and the loop history
    // keeps the stopped outcome.
    await page.click('[data-lf-records-stop="loop-gate-run"]');
    await waitFor(async () => (await page.locator('[data-lf-records-loop="running"]').count()) === 0, { label: 'loop card cleared after stop' });
    await waitFor(async () => (await page.locator('[data-lf-records-flash]').count()) === 1, { label: 'stop flash' });
    assert((await page.locator('[data-lf-records-flash]').innerText()).includes('循环已停止'), 'stop flash text');
    assertEqual(await page.locator('[data-lf-rail] [data-lf-rail-loop="running"]').count(), 0, 'rail loop marker cleared');
    await page.click('[data-lf-records-row="rec-gate-1"]');
    await waitFor(async () => (await page.locator('[data-lf-records-loop-row="loop-gate-run"]').count()) === 1, { label: 'stopped loop in history' });
    assert((await page.locator('[data-lf-records-loop-row="loop-gate-run"]').innerText()).includes('已停止'), 'stopped loop is named');

    // Create a record with a repro from the page.
    await page.click('[data-lf-records-new="true"]');
    await waitFor(async () => (await page.locator('#d-records-form-title').count()) === 1, { label: 'new record form' });
    await page.fill('#d-records-form-title', '整理发布记录');
    await page.fill('#d-records-form-scenario', '准备发布时整理版本号和资产清单。');
    await page.fill('#d-records-form-steps', '确认 CI 全绿\n打 tag\n运行 verify-release');
    await page.fill('#d-records-form-verification', 'verify-release 输出 PASS。');
    await page.fill('#d-records-form-tags', 'release, checklist');
    await page.fill('#d-records-form-repro-root', '/home/operator/project');
    await page.fill('#d-records-form-repro-actions', '[{"tool":"runs.exec","arguments":{"command":"echo ok"},"expect":{"exit_code":0}}]');
    await page.click('[data-lf-records-submit="true"]');
    await waitFor(async () => (await page.locator('#d-records-form-title').count()) === 0, { label: 'new record form closed' });
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-4"]').count()) === 1, { label: 'created row' });
    assert((await page.locator('[data-lf-records-row="rec-gate-4"]').innerText()).includes('整理发布记录'), 'created title');
    assert(state.records.some((record) => record.id === 'rec-gate-4' && record.repro && record.steps.length === 3), 'created record saved on the machine with its repro');

    // Search ranks on the machine; the page shows only matching rows.
    await page.fill('[data-lf-records-search]', 'checkout');
    await waitFor(async () => (await page.locator('[data-lf-records-row]').count()) === 1 && (await page.locator('[data-lf-records-row="rec-gate-1"]').count()) === 1, { label: 'search result' });
    await waitFor(() => state.recordsCalls.some((call) => call.tool === 'records.search' && call.query === 'checkout'), { timeoutMs: 4000, label: 'records.search call' });
    await page.fill('[data-lf-records-search]', '');
    await waitFor(async () => (await page.locator('[data-lf-records-row]').count()) === 3, { label: 'rows return after clearing search' });

    // Edit the new record: the title and revision move forward.
    await page.click('[data-lf-records-row="rec-gate-4"]');
    await waitFor(async () => (await page.locator('[data-lf-records-edit="true"]').count()) === 1, { label: 'edit action' });
    await page.click('[data-lf-records-edit="true"]');
    await waitFor(async () => (await page.locator('#d-records-form-title').count()) === 1, { label: 'edit form' });
    assertEqual(await page.inputValue('#d-records-form-title'), '整理发布记录', 'edit form prefill');
    await page.fill('#d-records-form-title', '整理发布记录（已编辑）');
    assertEqual(await page.locator('[data-lf-records-form]').getAttribute('data-lf-records-form'), 'edit', 'edit form mode');
    await page.click('[data-lf-records-submit="true"]');
    await waitFor(async () => (await page.locator('#d-records-form-title').count()) === 0, { label: 'edit form closed' });
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-4"]').innerText()).includes('整理发布记录（已编辑）'), { label: 'edited title' });
    assertEqual(state.records.find((record) => record.id === 'rec-gate-4').revision, 2, 'edit bumped revision');

    // Delete asks first (default focus is Cancel), moves the record to the recycle bin, and restore
    // brings it back. Then a permanent delete only from the recycle bin.
    await page.click('[data-lf-records-delete="true"]');
    await waitFor(async () => (await page.locator('[data-lf-records-confirm="true"]').count()) === 1, { label: 'delete confirmation' });
    assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-records-cancel')), 'true', 'delete default focus is Cancel');
    await page.click('[data-lf-records-cancel="true"]');
    await waitFor(async () => (await page.locator('[data-lf-records-confirm="true"]').count()) === 0, { label: 'delete cancelled' });
    assertEqual(await page.locator('[data-lf-records-row="rec-gate-4"]').count(), 1, 'cancel keeps the record');
    await page.click('[data-lf-records-delete="true"]');
    await waitFor(async () => (await page.locator('[data-lf-records-confirm="true"]').count()) === 1, { label: 'delete confirmation again' });
    await page.click('[data-lf-records-dialog-confirm="true"]');
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-4"]').count()) === 0, { label: 'record removed from active list' });
    await page.selectOption('[data-lf-records-status]', 'deleted');
    await waitFor(async () => (await page.locator('[data-lf-records-trash-note="true"]').count()) === 1 && (await page.locator('[data-lf-records-row="rec-gate-4"]').count()) === 1, { label: 'deleted record in recycle bin' });
    await page.click('[data-lf-records-row="rec-gate-4"]');
    await waitFor(async () => (await page.locator('[data-lf-records-restore="true"]').count()) === 1, { label: 'restore action' });
    await settle(page);
    await shot(page, evidenceDir, 'records-trash.png');
    const listsAfterRestore = state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length;
    await page.click('[data-lf-records-restore="true"]');
    await waitFor(() => state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length > listsAfterRestore, { timeoutMs: 4000, label: 'active list reload after restore' });
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-4"]').count()) === 1, { label: 'restored to active records' });
    assert(state.records.find((record) => record.id === 'rec-gate-4').deleted === false, 'restore cleared deleted');
    await settle(page);

    const listsBeforeDeleted = state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length;
    await page.selectOption('[data-lf-records-status]', 'deleted');
    await waitFor(() => state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length > listsBeforeDeleted, { timeoutMs: 4000, label: 'recycle-bin list read' });
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-trash"]').count()) === 1, { label: 'seeded trash row' });
    await settle(page);
    await page.click('[data-lf-records-row="rec-gate-trash"]');
    await waitFor(async () => (await page.locator('[data-lf-records-purge="true"]').count()) === 1, { label: 'purge action' });
    await page.click('[data-lf-records-purge="true"]');
    await waitFor(async () => (await page.locator('[data-lf-records-confirm="true"]').count()) === 1, { label: 'purge confirmation' });
    assertEqual(await page.evaluate(() => document.activeElement?.getAttribute('data-lf-records-cancel')), 'true', 'purge default focus is Cancel');
    await page.click('[data-lf-records-dialog-confirm="true"]');
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-trash"]').count()) === 0, { label: 'purged record gone' });
    await waitFor(async () => (await page.locator('[data-lf-records-empty="deleted"]').count()) === 1, { label: 'recycle bin empty after purge' });
    assert(!state.records.some((record) => record.id === 'rec-gate-trash'), 'purge removed the record from the machine');

    // The failed-loop filter keeps a record whose last repro failed visible and names the outcome.
    const listsBeforeAll = state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length;
    await page.selectOption('[data-lf-records-status]', 'all');
    await waitFor(() => state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length > listsBeforeAll, { timeoutMs: 4000, label: 'active list read after purge' });
    await waitFor(async () => (await page.locator('[data-lf-records-row="rec-gate-2"]').count()) === 1, { label: 'all rows after purge' });
    assert((await page.locator('[data-lf-records-row="rec-gate-2"]').innerText()).includes('上次循环失败'), 'failed repro stays visible in the list');
    const listsBeforeFailed = state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length;
    await page.selectOption('[data-lf-records-status]', 'failed');
    await waitFor(() => state.recordsCalls.filter((call) => call.tool === 'records.list' || call.tool === 'records.search').length > listsBeforeFailed, { timeoutMs: 4000, label: 'failed list read' });
    await waitFor(async () => (await page.locator('[data-lf-records-row]').count()) === 1 && (await page.locator('[data-lf-records-row="rec-gate-2"]').count()) === 1, { label: 'failed filter' });

    assertEqual(external.length, 0, `records page made no external requests: ${external.join(', ')}`);
    assertEqual(consoleErrors.length, 0, `records page had no console errors: ${consoleErrors.join(' | ')}`);
    evidence.shots = ['records-running.png', 'records-trash.png'];
    return evidence;
  } finally {
    await context.close();
    await fixture.close();
  }
}


async function runWorkbenchLeg(browser, html, evidenceDir) {
  // 2.2.23 web workbench linkage: a local selected task shows its record count and related chips,
  // a chip opens the record, and the save form writes a record linked to the task from a fresh
  // page. A remote machine shows the static local-only note and makes no records/loops call.
  const state = createState({ joined: true, scenario: 'multi' });
  const fixture = await startFixture(state, html);
  const { context, page, external, consoleErrors } = await newPage(browser, fixture.base, { onboarded: true, clock: state.at });
  const evidence = {};
  const shell = '[data-lf-shell]';
  const threadMain = `[data-lf-thread-task="${MAIN_ID}"]`;
  try {
    await goto(page, fixture.base);
    await waitFor(async () => (await page.locator(threadMain).count()) === 1, { label: 'local main thread' });
    await waitFor(async () => (await page.locator('[data-lf-related-record="rec-gate-1"]').count()) === 1, { label: 'related chip for MAIN task' });

    // Task-row count + related chips come from the local list seed and selected-task search.
    const mainCount = page.locator(`[data-lf-recent-task="${MAIN_ID}"] [data-lf-task-record-count]`);
    assertEqual(await mainCount.count(), 1, 'MAIN task row shows a record count');
    assertEqual(await mainCount.getAttribute('data-lf-task-record-count'), '1', 'MAIN record count value');
    assertEqual((await mainCount.textContent()) ?? '', '档案 1', 'MAIN record count label');
    assertEqual(await page.locator(`[data-lf-recent-task="${AUTO_ID}"] [data-lf-task-record-count]`).getAttribute('data-lf-task-record-count'), '1', 'AUTO record count value');
    assert((await page.locator('[data-lf-related-records]').innerText()).includes('操作档案 1 条'), 'related chips group label');
    const chip = page.locator('[data-lf-related-record="rec-gate-1"]');
    assert((await chip.innerText()).includes('修复 checkout 布局并验证跳转'), 'related chip shows the record title');
    assert(state.recordsCalls.some((call) => call.tool === 'records.list'), 'workbench seeded counts from records.list');
    assert(state.recordsCalls.some((call) => call.tool === 'records.search' && call.task_id === MAIN_ID), 'workbench searched the selected task');
    await noHorizontalOverflow(page, 'workbench home 1600', { allowHeight: true });
    await settle(page);
    await shot(page, evidenceDir, 'workbench-records.png');
    // Narrow phone: the count pill, related chips and save button never overflow the thread.
    await page.setViewportSize({ width: 390, height: 844 });
    await settle(page);
    await noHorizontalOverflow(page, 'workbench home 390', { allowHeight: true });
    await shot(page, evidenceDir, 'workbench-records-390.png');
    await page.setViewportSize({ width: 1600, height: 896 });
    await settle(page);

    // Clicking a chip opens that record on the records page.
    await page.click('[data-lf-related-record="rec-gate-1"]');
    await waitFor(async () => new URL(page.url()).hash === '#records/rec-gate-1', { label: 'chip opens the record route' });
    await waitFor(async () => (await page.locator('[data-lf-page="records"]').count()) === 1 && (await page.locator('[data-lf-records-row="rec-gate-1"]').count()) === 1, { label: 'records page opens rec-gate-1' });
    await waitFor(async () => (await page.locator('[data-lf-records-detail]').innerText()).includes('修复 checkout 布局并验证跳转'), { label: 'record detail open' });

    // Return home, then reload the page to prove the workbench reads records with a fresh page
    // transaction (the 2.2.22 page-txn gap: a fresh page must open its own records txn).
    await page.click('[data-lf-rail-btn="home"]');
    await waitFor(async () => new URL(page.url()).hash === '#home' && (await page.locator(threadMain).count()) === 1, { label: 'home after chip' });
    const txnsBeforeReload = state.mcpBodies.filter((body) => body?.params?.name === 'txn.begin').length;
    const listsBeforeReload = state.recordsCalls.filter((call) => call.tool === 'records.list').length;
    await page.reload({ waitUntil: 'domcontentloaded' });
    await page.waitForSelector(shell, { timeout: 20000 });
    await waitFor(async () => (await page.locator(threadMain).count()) === 1, { label: 'fresh page main thread' });
    await waitFor(async () => (await page.locator('[data-lf-related-record="rec-gate-1"]').count()) === 1, { label: 'fresh page related chip' });
    await waitFor(() => state.recordsCalls.filter((call) => call.tool === 'records.list').length > listsBeforeReload, { timeoutMs: 4000, label: 'fresh page records.list seed' });
    assert(state.mcpBodies.filter((body) => body?.params?.name === 'txn.begin').length > txnsBeforeReload, 'fresh page opened its own work-transaction');
    assert(state.recordsCalls.filter((call) => call.tool === 'records.search' && call.task_id === MAIN_ID).length >= 2, 'fresh page searched the task again');

    // Save the task as a new linked record from the fresh page.
    await page.click('[data-lf-save-record-open]');
    await waitFor(async () => (await page.locator('[data-lf-record-preset]').count()) === 1, { label: 'save record form open' });
    assertEqual(await page.inputValue('#d-records-preset-title'), MAIN_TITLE, 'save form prefilled with the task title');
    assert((await page.inputValue('#d-records-preset-scenario')).includes(MAIN_TITLE), 'save form scenario names the task');
    assert((await page.inputValue('#d-records-preset-steps')).includes(MAIN_PLAN[0]), 'save form steps come from the task plan');
    await page.setViewportSize({ width: 390, height: 844 });
    await settle(page);
    await noHorizontalOverflow(page, 'save record modal 390', { allowHeight: true });
    await shot(page, evidenceDir, 'workbench-save-390.png');
    await page.setViewportSize({ width: 1600, height: 896 });
    await settle(page);
    const savedTitle = '复盘：修复 checkout 布局';
    await page.fill('#d-records-preset-title', savedTitle);
    await page.fill('#d-records-preset-scenario', '任务完成后复盘 checkout 布局修复过程。');
    await page.fill('#d-records-preset-steps', '复现错位并定位原因\n修复栅格与订单摘要布局\n验证结算流程');
    await page.click('[data-lf-record-preset-submit="true"]');
    await waitFor(async () => (await page.locator('[data-lf-record-saved="true"]').count()) === 1, { label: 'save success line' });
    assert((await page.locator('[data-lf-record-saved="true"]').innerText()).includes(savedTitle), 'success line names the saved record');
    await waitFor(async () => (await page.locator('[data-lf-related-record="rec-gate-4"]').count()) === 1, { label: 'new chip after save' });
    assertEqual(await page.locator('[data-lf-record-preset]').count(), 0, 'save modal closed after success');
    const savedRecord = state.records.find((record) => record.id === 'rec-gate-4');
    assert(savedRecord?.title === savedTitle, 'saved record has the operator title');
    assertEqual(savedRecord?.task_id, MAIN_ID, 'saved record is linked to the task');
    const saveCall = state.recordsCalls.find((call) => call.tool === 'records.save');
    assertEqual(saveCall?.task_id, MAIN_ID, 'records.save call carried task_id');
    const saveBody = state.mcpBodies.filter((body) => body?.params?.name === 'records.save').at(-1);
    assert(String(saveBody?.params?.arguments?.key ?? '').startsWith(`operator-task:${MAIN_ID}:`), `save used the per-opening link key: ${JSON.stringify(saveBody?.params?.arguments?.key)}`);
    assertEqual(savedRecord?.source, 'operator', 'saved record is operator-authored');
    await settle(page);
    await shot(page, evidenceDir, 'workbench-record-saved.png');

    // The saved line's link opens the new record.
    await page.click('[data-lf-record-saved-open]');
    await waitFor(async () => new URL(page.url()).hash === '#records/rec-gate-4', { label: 'saved-open opens the new record route' });
    await waitFor(async () => (await page.locator('[data-lf-page="records"]').count()) === 1 && (await page.locator('[data-lf-records-row="rec-gate-4"]').count()) === 1, { label: 'records page shows the new record' });
    await waitFor(async () => (await page.locator('[data-lf-records-detail]').innerText()).includes(savedTitle), { label: 'new record detail open' });

    // Remote machine: static local-only note, no save control, no marker/chips and no record call.
    await page.click('[data-lf-rail-btn="home"]');
    await waitFor(async () => (await page.locator(threadMain).count()) === 1 && (await page.locator('[data-lf-related-record="rec-gate-4"]').count()) === 1, { label: 'home before remote selection' });
    const recordsBeforeRemote = state.recordsCalls.length;
    const mcpBeforeRemote = state.mcpBodies.length;
    await page.selectOption('[data-lf-machine-selector]', OTHER_ID.slice(0, 12));
    await waitFor(async () => (await page.locator('[data-lf-thread-task="task-remote-1"]').count()) === 1, { label: 'remote thread' });
    await waitFor(async () => (await page.locator('[data-lf-related-remote="true"]').count()) === 1, { label: 'remote records note' });
    const remoteNote = await page.locator('[data-lf-related-remote="true"]').innerText();
    assert(remoteNote.includes('操作档案只保存在执行这台任务的电脑上'), `remote note explains local-only records: ${remoteNote}`);
    assertEqual(await page.locator('[data-lf-save-record-open]').count(), 0, 'no save button on a remote machine');
    assertEqual(await page.locator('[data-lf-related-records]').count(), 0, 'no related chips on a remote machine');
    assertEqual(await page.locator('[data-lf-task-record-count]').count(), 0, 'no task-record markers on a remote machine');
    assertEqual(await page.locator('[data-lf-related-retry]').count(), 0, 'no records retry on a remote machine');
    await settle(page);
    assertEqual(state.recordsCalls.length, recordsBeforeRemote, 'remote selection made no records/loops call');
    const leakedRemote = state.mcpBodies.slice(mcpBeforeRemote).filter((body) => /^(records|loops)\./.test(String(body?.params?.name ?? '')));
    assertEqual(leakedRemote.length, 0, `remote selection sent no records/loops tools: ${leakedRemote.map((body) => body?.params?.name).join(',')}`);
    await assertNoHumanControls(page, state, 'workbench remote');
    await noHorizontalOverflow(page, 'remote workbench 1600', { allowHeight: true });
    await shot(page, evidenceDir, 'workbench-records-remote.png');

    assertEqual(external.length, 0, `workbench made no external requests: ${external.join(', ')}`);
    assertEqual(consoleErrors.length, 0, `workbench had no console errors: ${consoleErrors.join(' | ')}`);
    evidence.shots = ['workbench-records.png', 'workbench-records-390.png', 'workbench-save-390.png', 'workbench-record-saved.png', 'workbench-records-remote.png'];
    return evidence;
  } finally {
    await context.close();
    await fixture.close();
  }
}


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

/**
 * A page can pass the document scrollWidth check and still clip a card's content inside an
 * `overflow: hidden` surface (the old workbench's 390 bug: the stage window was wider than the
 * viewport, so its header facts and terminal were cut off). Check every visible box under the
 * root: nothing may stick out past the viewport unless it lives inside a deliberate horizontal
 * scroller. Returns offenders so the failure names the elements, not just a number.
 */
async function noClippedBoxes(page, selector, where) {
  const bad = await page.evaluate((sel) => {
    const root = document.querySelector(sel);
    if (!root) return [{ why: 'missing root' }];
    const out = [];
    const vw = window.innerWidth;
    for (const el of [root, ...root.querySelectorAll('*')]) {
      const style = getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden') continue;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) continue;
      if (rect.left >= -1 && rect.right <= vw + 1) continue;
      let scroller = false;
      for (let parent = el.parentElement; parent; parent = parent.parentElement) {
        const ps = getComputedStyle(parent);
        if ((ps.overflowX === 'auto' || ps.overflowX === 'scroll') && parent.scrollWidth > parent.clientWidth + 1) {
          scroller = true;
          break;
        }
      }
      if (scroller) continue;
      out.push({
        tag: el.tagName.toLowerCase(),
        cls: String(el.className?.baseVal ?? el.className ?? '').slice(0, 70),
        text: (el.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 60),
        l: Math.round(rect.left),
        r: Math.round(rect.right)
      });
    }
    return out.slice(0, 10);
  }, selector);
  assertEqual(bad.length, 0, `${where}: no visible box is clipped horizontally: ${JSON.stringify(bad)}`);
}

/**
 * Content can also overflow inside its own box (a button whose label is wider than the button,
 * a command row wider than the window body that hides the overflow) while every box stays inside
 * the viewport. Deliberate horizontal scrollers, ellipsis truncation and line clamps are skipped;
 * everything else must have scrollWidth ≈ clientWidth.
 */
async function noOverflowingContent(page, selector, where) {
  const bad = await page.evaluate((sel) => {
    const root = document.querySelector(sel);
    if (!root) return [{ why: 'missing root' }];
    const out = [];
    for (const el of [root, ...root.querySelectorAll('*')]) {
      const style = getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden') continue;
      if (style.overflowX === 'auto' || style.overflowX === 'scroll') continue;
      if (style.textOverflow === 'ellipsis') continue;
      const clamp = style.getPropertyValue('-webkit-line-clamp');
      if (clamp !== '' && clamp !== 'none') continue;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0 || el.clientWidth <= 0) continue;
      if (el.scrollWidth > el.clientWidth + 2) {
        out.push({
          tag: el.tagName.toLowerCase(),
          cls: String(el.className?.baseVal ?? el.className ?? '').slice(0, 60),
          text: (el.textContent ?? '').trim().replace(/\s+/g, ' ').slice(0, 50),
          sw: el.scrollWidth,
          cw: el.clientWidth,
          ov: style.overflowX
        });
      }
    }
    return out.slice(0, 10);
  }, selector);
  assertEqual(bad.length, 0, `${where}: no content overflows its box: ${JSON.stringify(bad)}`);
}

async function waitDesk(page) {
  await goto(page, page.url().replace(/\/[^/]*$/, '') || undefined);
}

async function settle(page) {
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(160);
}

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
const LEGS = ['local', 'home', 'states', 'layout', 'access', 'update', 'devices', 'records', 'workbench', 'en'];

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
        const runners = { local: runLocalLeg, home: runHomeLeg, states: runStatesLeg, layout: runLayoutLeg, access: runAccessLeg, update: runUpdateLeg, devices: runDevicesLeg, records: runRecordsLeg, workbench: runWorkbenchLeg, en: runEnLeg };
        const evidence = await runners[leg](browser, html, evidenceDir);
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
