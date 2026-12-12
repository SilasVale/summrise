// Acceptance expectations and page observations: semantic expectation builders,
// bounded page-state readers (workspace/browser/files/operations), Files fixture
// helpers, and semantic-tree capture/assertion used by the scenario runner.
// Split from scripts/device-ui-browser.mjs (architecture refactor R5); the entry
// module re-exports the public names so existing import paths are unchanged.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { key, keyboardStart, requireThat, shiftTabTo, screenshot, tabTo } from './cdp.mjs';

const ACTIVITY_SEMANTIC_HEADINGS = Object.freeze({
  'activity-working': { role: 'heading', name: "Make the machine's work understandable 让设备工作清楚可见", level: 1, count: 1, hidden: false },
  'activity-refused': { role: 'heading', name: "Make the machine's work understandable 让设备工作清楚可见", level: 1, count: 1, hidden: false },
  'activity-closed-failure': { role: 'heading', name: 'The goal for this session is not retained.', level: 1, count: 1, hidden: false },
  'activity-aborted': { role: 'heading', name: "Make the machine's work understandable 让设备工作清楚可见", level: 1, count: 1, hidden: false },
  'activity-orphan': { role: 'heading', name: 'No session on this machine — the work in this record names no session.', level: 1, count: 1, hidden: false },
  'activity-no-goal': { role: 'heading', name: 'No goal set for this session.', level: 1, count: 1, hidden: false },
  'activity-no-session-empty': { role: 'heading', name: 'No session on this machine — nothing has been run yet.', level: 1, count: 1, hidden: false },
  'activity-no-session-recorded': { role: 'heading', name: 'No session on this machine — the work in this record names no session.', level: 1, count: 1, hidden: false },
  'activity-unreadable': { role: 'heading', name: 'The record is unreadable.', level: 1, count: 1, hidden: false },
  'activity-multi-long': { role: 'heading', namePrefix: 'InspectLongWorkspaceAndExplainObservedResults检查超长工作目录与实际结果', level: 1, count: 1, hidden: false },
  'activity-missing-session': { role: 'heading', name: 'Session session-fixture-missing is not in this record.', level: 1, count: 1, hidden: false },
});
const PANEL_BROWSER_CASES = new Set(['panel-workspace-working', 'panel-workspace-browser']);
const PANEL_MACHINE_CASES = new Set([
  'panel-first', 'panel-empty', 'panel-unreadable', 'panel-workspace-machine',
  'panel-workspace-empty', 'panel-workspace-browser', 'panel-workspace-files',
]);
const PANEL_EMPTY_CASES = new Set(['panel-first', 'panel-empty', 'panel-workspace-empty']);
// The Activity page renders its session spine under one heading when a session is known, and the
// device-wide session list under another when it is not. Both are real `h2` regions; the fixtures
// below are the cases where each one is the page's second heading.
const ACTIVITY_SPINE_HEADING = Object.freeze({
  role: 'heading', name: 'Inspect the isolated workspace and report observed results', level: 2, count: 1, hidden: false,
});
const ACTIVITY_DEVICE_SESSIONS_HEADING = Object.freeze({
  role: 'heading', name: 'Machine sessions', level: 2, count: 1, hidden: false,
});
const ACTIVITY_DEVICE_SESSIONS_CASES = new Set([
  'activity-orphan', 'activity-no-session-empty', 'activity-no-session-recorded', 'activity-unreadable',
  // A goal longer than the 160-character semantic cap produces two long headings (the goal, twice
  // named) and the device-session list below them; there is no separate spine heading to assert.
  'activity-multi-long',
  // An unknown explicit `?session` selects no session, so there is no ledger and no spine heading:
  // the page's second heading is the rail's "Machine sessions".
  'activity-missing-session',
]);
const machineSelectedFact = Object.freeze({ role: 'option', name: 'Unattributed work', selected: true, hidden: false });
const followOnFact = Object.freeze({ role: 'button', name: 'Following live', pressed: true, hidden: false });
const followOffFact = Object.freeze({ role: 'button', name: 'Follow live', pressed: false, hidden: false });
const isMachineSelectedFact = fact => fact?.role === 'option' && fact.name === 'Unattributed work'
  && fact.selected === true && fact.hidden === false;
const isFollowOnFact = fact => fact?.role === 'button' && fact.name === 'Following live'
  && fact.pressed === true && fact.hidden === false;

// A live panel's data decides which audit note is truthful, so a live expectation cannot require one.
// It can and must still forbid the note of the wrong scope: a selected Session may never claim the
// device recorded nothing, and Machine work may never claim a Session recorded nothing.
const auditNoteScope = (fact, names) => {
  if (fact?.role !== 'status') return null;
  if (fact.name === names.deviceEmpty) return 'device';
  if (fact.name === names.sessionEmpty) return 'session';
  if (fact.name === names.unreadable) return 'unreadable';
  return null;
};

export function adaptPanelSemanticExpectation(expectation, { selection = 'current', follow = true, settledBrowser = false, audit = 'normal', auditNotes = null } = {}) {
  // In the flat IA the machine-scope fact is owned by the Work/Overview presets (the Activity
  // filter's selected "Unattributed work" option), not injected into every view: Live has no
  // session combobox. Presets that own it flip required/forbidden with the selected scope.
  // Only the Work/Overview presets own the Activity-filter scope fact. A Live view has no session
  // combobox, so a generic terminal interaction must not inherit it.
  const ownsMachineFact = expectation.required.some(fact => fact.role === 'region' && fact.name === 'AI activity')
    && [...expectation.required, ...expectation.forbidden].some(isMachineSelectedFact);
  let required = expectation.required.filter(fact => !isMachineSelectedFact(fact));
  let forbidden = expectation.forbidden.filter(fact => !isMachineSelectedFact(fact));
  if (ownsMachineFact) {
    if (selection === 'machine') required.push(machineSelectedFact);
    else forbidden.push(machineSelectedFact);
  }
  if (audit === 'live' && auditNotes) {
    // The physical state is unknown; the scope rule is not. Keep exactly the notes this selection
    // may never show, and drop the ones its own data legitimately produced.
    const allowed = selection === 'current' ? ['session', 'unreadable']
      : selection === 'machine' ? ['device', 'unreadable'] : ['unreadable'];
    required = required.filter(fact => !auditNoteScope(fact, auditNotes));
    forbidden = forbidden.filter(fact => {
      const scope = auditNoteScope(fact, auditNotes);
      return scope === null || !allowed.includes(scope);
    });
  }
  if (!follow) {
    required = required.filter(fact => !isFollowOnFact(fact));
    forbidden = forbidden.filter(fact => !isFollowOnFact(fact));
    required.push(followOffFact);
    forbidden.push(followOnFact);
  }
  if (settledBrowser) {
    required = required.filter(fact => !(fact.role === 'status'
      && ['Browser idle', 'No browser action yet.'].includes(fact.name)));
    required.push({ role: 'status', parentRole: 'tabpanel', parentName: 'Browser', live: 'polite', hidden: false, count: 2 });
    const targetOption = { role: 'option', parentRole: 'combobox', parentName: 'Browser tab', hidden: false };
    forbidden.push({ ...targetOption, namePrefix: 'Target ' }, { ...targetOption, namePrefix: 'https://' },
      { ...targetOption, namePrefix: 'http://' });
  }
  return { ...expectation, required, forbidden };
}

export function panelSemanticExpectation(presets, { view = 'terminal', selection = 'current', audit = 'normal', follow = true, settledBrowser = false, auditNotes = null, heading = null } = {}) {
  const expectation = selection === 'missing' ? presets.panelMissingSession
    : view === 'operations' ? presets.panelOperations
      : view === 'files' ? presets.panelFiles
        : view === 'browser' ? presets.panelBrowser
        : audit === 'unreadable' ? presets.panelUnreadableAudit
          : audit === 'empty' ? presets.panelEmptyAudit : presets.panelNormal;
  const adapted = adaptPanelSemanticExpectation(expectation, { selection, follow, settledBrowser, audit, auditNotes });
  // R10-365 approved IA: the duplicate footer status line is gone, so `contentinfo` is not a
  // panel landmark. Replace that old-IA fact with a stricter new one: exactly one visible h1
  // naming the view that the single navigation surface selected.
  adapted.required = adapted.required.filter(fact => fact.role !== 'contentinfo');
  if (view === 'files' && audit !== 'normal' && auditNotes) {
    const note = audit === 'empty' ? auditNotes.deviceEmpty : auditNotes.unreadable;
    adapted.required.push({ role: 'status', name: note, live: 'polite', hidden: false });
    adapted.forbidden = adapted.forbidden.filter(fact => fact.name !== note);
  }
  return adapted;
}

function activitySemanticExpectation(name) {
  const heading = ACTIVITY_SEMANTIC_HEADINGS[name];
  requireThat(heading, 'activity semantic heading expectation missing');
  return {
    required: [
      { role: 'main', count: 1, hidden: false }, heading,
      { role: 'article', name: 'Session work', count: 1, hidden: false },
      ACTIVITY_DEVICE_SESSIONS_CASES.has(name) ? ACTIVITY_DEVICE_SESSIONS_HEADING : ACTIVITY_SPINE_HEADING,
      { role: 'status', name: name === 'activity-unreadable' ? 'stale · record unreadable' : 'live', live: 'polite', count: 1, hidden: false },
    ],
    forbidden: [],
  };
}

// The approved phone layout (task-506 / cfdac2b6, `FINAL_PHONE_APP_BAR` in panel.rs) hides
// `.statusbar` at <=700px: there is no `contentinfo` landmark and no footer "Machine details"
// link to assert on a phone — the version/scope live in the top summary and Machine is reached
// from the four-tab bar, while the two real routes are covered by the native-menu nav checks.
// `commonRequired` predates that CSS change and still requires both desktop-only facts on every
// viewport, which made all 11 phone cases fail with no product defect. Drop exactly those two
// facts at phone widths; keep them required at 1280/1440 so the desktop statusbar contract is
// still asserted. Never drop any other fact or loosen a state/role/name match.
const PHONE_HIDDEN_FACTS = fact => fact.role === 'contentinfo'
  || fact.role === 'link' && fact.name === 'Machine details';

// Scope by the width the semantic tree actually captured, so every assertion path (visual cases,
// Files root/subdirectory/preview/diff, live follow interactions) gets the same rule without a
// caller-specific width argument that could drift. Desktop presets stay untouched.
const phoneScopedExpectation = (tree, expectation) => {
  const width = tree?.viewport?.width;
  return Number.isInteger(width) && width > 0 && width <= 700
    ? { ...expectation, required: expectation.required.filter(fact => !PHONE_HIDDEN_FACTS(fact)) }
    : expectation;
};

// Fixture pages pick their view in device/device/src/http.rs:device_ui_fixture_page. Mirror that
// server choice in the expectation so the one h1 is checked against the view actually rendered.
const FIXTURE_HEADING = Object.freeze({
  'panel-normal': 'Overview',
  'panel-first': 'Timeline', 'panel-empty': 'Timeline', 'panel-unreadable': 'Timeline',
  'panel-bounded-long': 'Overview', 'panel-workspace-working': 'Terminal',
  'panel-workspace-machine': 'Timeline', 'panel-workspace-empty': 'Timeline',
  'panel-workspace-browser': 'Terminal', 'panel-workspace-files': 'Terminal',
  'panel-workspace-bounded-long': 'Terminal',
});

export function semanticExpectationForCase(item, presets, auditNotes = null) {
  if (item.kind === 'activity') return activitySemanticExpectation(item.name);
  const expectation = panelSemanticExpectation(presets, {
    // Fixture pages use the server-selected view (work/live); the h1 fact below pins it exactly.
    view: item.view === 'files' ? 'files' : PANEL_BROWSER_CASES.has(item.name) ? 'browser' : 'overview',
    selection: PANEL_MACHINE_CASES.has(item.name) ? 'machine' : 'current',
    audit: PANEL_EMPTY_CASES.has(item.name) ? 'empty' : item.name === 'panel-unreadable' ? 'unreadable' : 'normal',
    follow: item.view !== 'files',
    settledBrowser: PANEL_BROWSER_CASES.has(item.name),
    auditNotes,
  });
  // Replace the removed footer landmark with a stricter new-IA fact at CASE level only — an
  // interaction may legitimately be on a different view and owns its own h1 expectation.
  expectation.required = expectation.required.filter(fact => fact.role !== 'contentinfo');
  expectation.required.push({ role: 'heading', name: FIXTURE_HEADING[item.name] || 'Overview',
    level: 1, hidden: false, count: 1 });
  return expectation;
}

export async function workspaceObservation(cdp) {
  return cdp.evaluate(`(() => {
    const rows = [...document.querySelectorAll('#workspace-events [data-event-id]')].map(row => {
      const evidence = {};
      for (const term of row.querySelectorAll('.workspace-event-evidence dt')) {
        evidence[term.textContent.trim()] = term.nextElementSibling?.textContent.trim() || '';
      }
      return { id: row.dataset.eventId || '', group: row.dataset.group || '', status: row.dataset.status || '',
        label: row.querySelector('.chip')?.textContent.trim() || '', time: row.querySelector('.workspace-event-time')?.textContent.trim() || '',
        summary: row.querySelector('.workspace-event-summary p')?.textContent.trim() || '', tool: evidence.Tool || '',
        args: evidence.Arguments || '', outcome: evidence.Outcome || '', session: row.dataset.session || '', txn: row.dataset.txn || '',
        disclosureCount: row.querySelectorAll('.workspace-event-evidence').length };
    });
    return { rows, disclosureCount: rows.reduce((total, row) => total + row.disclosureCount, 0),
      duplicateIds: rows.length - new Set(rows.map(row => row.id)).size,
      follow: document.querySelector('#follow-current')?.getAttribute('aria-pressed') === 'true',
      view: document.querySelector('#live-tabs [aria-selected="true"]')?.dataset.view || '',
      terminalHidden: !!document.querySelector('#terminal-pane')?.hidden, browserHidden: !!document.querySelector('#browser-pane')?.hidden,
      filesHidden: !!document.querySelector('#files-pane')?.hidden,
      status: document.querySelector('#workspace-status')?.textContent.trim() || '' };
  })()`);
}

export async function browserObservation(cdp) {
  return cdp.evaluate(`(() => {
    const select = document.querySelector('#browser-targets');
    const frame = document.querySelector('#browser-frame');
    return { targets: [...(select?.options || [])].map(option => ({ value: option.value, label: option.textContent.trim() })),
      selectedTarget: select?.value || '', address: document.querySelector('#browser-address')?.value || '',
      paneHidden: !!document.querySelector('#browser-pane')?.hidden, frameTarget: frame?.dataset.target || '',
      frameSource: frame?.getAttribute('src') || '', stream: frame?.dataset.stream || '',
      operation: document.querySelector('#browser-operation')?.textContent.trim() || '',
      status: document.querySelector('#browser-status')?.textContent.trim() || '',
      lastFrame: document.querySelector('#browser-frame-time')?.textContent.trim() || '' };
  })()`);
}

// Chromium's own targets are not pages the panel can drive. Newer builds add auxiliary kinds
// (`service_worker`, `browser_ui`, ...); a browser-control page is only useful when it has a page
// socket and is not one of Chrome's internal UI schemes. Keep about: acceptable: a fresh browser
// often exposes only about:blank, and older Chromium did too.
const INTERNAL_PAGE_SCHEMES = ['devtools://', 'chrome://', 'chrome-untrusted://', 'edge://'];
const isRealPageTarget = target => !!target && target.type === 'page' && target.type !== 'browser_ui' && target.type !== 'service_worker'
  && typeof target.webSocketDebuggerUrl === 'string' && target.webSocketDebuggerUrl.startsWith('ws')
  && !INTERNAL_PAGE_SCHEMES.some(scheme => String(target.url || '').toLowerCase().startsWith(scheme));

// A target label is `${title} — ${url}`. Chrome can report the URL before the document title
// reaches /json/list, and data: URLs carry the title percent-encoded. Match the marker in either
// spelling so the real newly opened page is found even when its title arrives late. Browser-safe:
// this function is stringified into CDP Runtime.evaluate expressions below.
function openedPageLabelMatches(label, marker) {
  const plain = String(marker || '').replace(/\s+/g, ' ');
  if (!plain) return false;
  const encoded = encodeURIComponent(plain);
  let text = String(label || '');
  // A target label is `${title} — ${url}`: the title may be plain or percent-encoded, and the
  // data: URL can be encoded more than once. Decode a bounded number of times, accepting either
  // spelling of the marker at every step, without ever trusting the label as code.
  for (let i = 0; i < 3; i += 1) {
    if (text.includes(plain) || text.includes(encoded)) return true;
    let decoded;
    try { decoded = decodeURIComponent(text.replace(/\+/g, ' ')); } catch { return false; }
    if (decoded === text) return false;
    text = decoded;
  }
  return text.includes(plain);
}

export async function filesObservation(cdp) {
  return cdp.evaluate(`(() => {
    const pane = document.querySelector('#files-pane');
    const list = document.querySelector('#files-list');
    const status = document.querySelector('#files-status');
    const retry = document.querySelector('#files-retry');
    const text = pane?.textContent || '';
    const active = document.activeElement;
    return { paneHidden: !!pane?.hidden, path: pane?.dataset.path || '', focusId: active?.id || '',
      breadcrumbs: [...(pane?.querySelectorAll('#files-breadcrumbs button') || [])].map(button => ({
        label: button.textContent.trim(), path: button.dataset.path || '',
        current: button.getAttribute('aria-current'), disabled: button.disabled })),
      rows: [...(list?.querySelectorAll('.files-row') || [])].map(row => ({
        name: row.querySelector('.files-name')?.textContent.trim() || '',
        kind: row.querySelector('.files-kind')?.textContent.trim() || '',
        len: row.querySelector('.files-length')?.textContent.trim() || '' })),
      // Preview buttons also carry data-path, but they are not directory navigation.
      directoryPaths: [...(list?.querySelectorAll('.files-directory[data-path]') || [])].map(button => button.dataset.path || ''),
      status: status?.textContent.trim() || '', state: status?.dataset.state || '',
      retryHidden: !!retry?.hidden, listHidden: !!list?.hidden,
      listTabIndex: list?.getAttribute('tabindex') ?? null,
      listScrollHeight: Number(list?.scrollHeight || 0), listClientHeight: Number(list?.clientHeight || 0),
      listScrollTop: Number(list?.scrollTop || 0),
      privacy: !text.includes('private-file-contents') && !text.includes('private-symlink-target') && !text.includes('/tmp/') };
  })()`);
}

// Preview facts stay deliberately content-free: the pane's text is a bounded window, not an
// accessibility label, and no byte of it is copied into an acceptance observation.
export async function filesPreviewObservation(cdp) {
  return cdp.evaluate(`(() => {
    const pane = document.querySelector('#files-pane');
    const list = document.querySelector('#files-list');
    const preview = document.querySelector('#files-preview-pane');
    const status = document.querySelector('#files-preview-status');
    const text = document.querySelector('#files-preview-text');
    const close = document.querySelector('#files-preview-close');
    const active = document.activeElement;
    return { previewPaths: [...(list?.querySelectorAll('[id="files-preview"][data-path]') || [])].map(button => button.dataset.path || ''),
      directoryPaths: [...(list?.querySelectorAll('.files-directory[data-path]') || [])].map(button => button.dataset.path || ''),
      previewHidden: !!preview?.hidden, previewStatus: status?.textContent.trim() || '',
      previewState: status?.dataset.state || '', previewCloseHidden: !!close?.hidden,
      previewTextLength: Number(text?.textContent?.length || 0),
      focusId: active?.id || '', paneHidden: !!pane?.hidden };
  })()`);
}

// Diff facts stay content-free: the <pre> holds a bounded window assigned with textContent, so only
// its length is observed. No baseline, diff line or host path enters an acceptance observation.
export async function filesDiffObservation(cdp) {
  return cdp.evaluate(`(() => {
    const pane = document.querySelector('#file-diff-pane');
    const status = document.querySelector('#file-diff-status');
    const text = document.querySelector('#file-diff-text');
    const close = document.querySelector('#file-diff-close');
    const active = document.activeElement;
    const rows = [...document.querySelectorAll('#workspace-events .workspace-event')].map(row => {
      const tool = row.querySelector('[data-evidence="tool"]')?.textContent.trim() || '';
      const args = row.querySelector('[data-evidence="arguments"]')?.textContent || '';
      return { tool, hasPath: args.includes('path='), buttons: row.querySelectorAll('.files-diff-button').length };
    });
    return { rows, paneHidden: !!pane?.hidden, diffStatus: status?.textContent.trim() || '',
      diffState: status?.dataset.state || '', diffCloseHidden: !!close?.hidden,
      diffTextLength: Number(text?.textContent?.length || 0), focusId: active?.id || '' };
  })()`);
}

export async function operationsObservation(cdp) {
  return cdp.evaluate(`(() => {
    const pane = document.querySelector('#ops-pane');
    const list = document.querySelector('#ops-list');
    const status = document.querySelector('#ops-status');
    const text = pane?.textContent || '';
    return { paneHidden: !!pane?.hidden,
      rows: [...(list?.querySelectorAll('.ops-row') || [])].map(row => ({
        id: row.dataset.opId || '', tool: row.dataset.tool || '', status: row.dataset.status || '',
        label: row.querySelector('.chip')?.textContent.trim() || '',
        group: row.querySelector('.ops-group')?.textContent.trim() || '',
        summary: row.querySelector('.ops-summary p')?.textContent.trim() || '',
        time: row.querySelector('.ops-time')?.textContent.trim() || '' })),
      status: status?.textContent.trim() || '',
      privacy: !text.includes('https://') && !text.includes('url=') && !text.includes('command=')
        && !text.includes('panel-token') && !text.includes('/tmp/') };
  })()`);
}

export function filesRootExpectation(platform = process.platform) {
  const rows = [
    Object.freeze({ name: 'README.md', kind: 'File', len: '14 bytes' }),
    Object.freeze({ name: 'docs', kind: 'Directory', len: '—' }),
    Object.freeze({ name: 'empty', kind: 'Directory', len: '—' }),
  ];
  if (platform !== 'win32') rows.push(Object.freeze({ name: 'workspace-link', kind: 'Other', len: '—' }));
  return Object.freeze({ rows: Object.freeze(rows), status: `${rows.length} entries in this directory.` });
}
export const FILES_ROOT = filesRootExpectation();
const FILES_DOCS_ROWS = Object.freeze([
  Object.freeze({ name: 'guide.md', kind: 'File', len: '13 bytes' }),
  Object.freeze({ name: 'nested', kind: 'Directory', len: '—' }),
]);
const FILES_NESTED_ROWS = Object.freeze(Array.from({ length: 40 }, (_, index) => Object.freeze({
  name: `note-${String(index).padStart(2, '0')}.txt`, kind: 'File', len: '15 bytes',
})));

export function filesSemanticExpectation(presets, status, state, auditNotes, preview = false) {
  // An open preview uses the preset that expects both live statuses and the named controls; the
  // ordinary Files preset still expects exactly one, so neither state can pass as the other.
  const expectation = preview
    ? adaptPanelSemanticExpectation(presets.panelFilesPreview, { selection: 'machine', follow: false, audit: 'normal', auditNotes })
    : panelSemanticExpectation(presets, { view: 'files', selection: 'machine',
      follow: false, audit: 'normal', auditNotes });
  void auditNotes;
  const listFact = state === 'success'
    ? { role: 'list', name: 'Workspace files', hidden: false }
    : { role: 'list', parentRole: 'tabpanel', parentName: 'Files', hidden: true, count: 1 };
  return { ...expectation, required: [...expectation.required.filter(fact => !(fact.role === 'list' && fact.name === 'Workspace files')),
    listFact,
    { role: 'status', name: status, parentRole: 'tabpanel', parentName: 'Files', live: 'polite', hidden: false }],
  forbidden: expectation.forbidden };
}

export function filesDiffSemanticExpectation(presets, status, state) {
  // A diff open keeps the Files list alive, so the tabpanel carries two statuses and the per-row
  // button. The <pre> is excluded from the semantic tree; no diff body can become a semantic name.
  const expectation = adaptPanelSemanticExpectation(presets.panelFileDiff, { selection: 'machine', follow: false });
  const listFact = state === 'success'
    ? { role: 'list', name: 'Workspace files', hidden: false }
    : { role: 'list', parentRole: 'tabpanel', parentName: 'Files', hidden: true, count: 1 };
  return { ...expectation, required: [...expectation.required.filter(fact => !(fact.role === 'list' && fact.name === 'Workspace files')),
    listFact,
    { role: 'status', name: status, parentRole: 'tabpanel', parentName: 'Files', live: 'polite', hidden: false }],
  forbidden: expectation.forbidden };
}

export async function waitForFilesState(cdp, state) {
  await cdp.until(`document.querySelector('#files-status')?.dataset.state === ${JSON.stringify(state)}`, `Files state ${state} did not settle`);
}

export function requireFilesListing(observed, { path, rows, status, state }) {
  requireThat(!observed.paneHidden && observed.privacy, 'Files pane must be visible and exclude content, targets, and host paths');
  requireThat(observed.path === path && observed.state === state && observed.status === status,
    `unexpected Files state: ${JSON.stringify({ path: observed.path, state: observed.state, status: observed.status })}`);
  requireThat(JSON.stringify(observed.rows) === JSON.stringify(rows), 'Files rows changed names, kinds, lengths, or order');
}

export async function assertFilesLayout(cdp, helper, width, label, checkFocus = false) {
  const checked = await snapshot(cdp, helper, { caseName: label, viewportWidth: width,
    expectedH1Count: 1, expectedRoute: '/panel', checkFocus });
  requireAudit(checked, `${label} accessibility/layout check failed: ${(checked.failures || []).map(failure => failure.check).join(',')}`);
  return checked;
}

export async function exerciseFilesFixtureKeyboard({ cdp, item, width, runDir, helper, semanticHelper }) {
  const presets = semanticHelper.deviceUiSemanticExpectations;
  await keyboardStart(cdp);
  await tabTo(cdp, '#files-list button[data-path="docs"]');
  const focused = await assertFilesLayout(cdp, helper, width, `${item.name}-directory-focus-${width}`, true);
  await key(cdp, 'Enter', 'Enter', 13);
  await waitForFilesState(cdp, 'success');
  const docs = await filesObservation(cdp);
  requireFilesListing(docs, { path: 'docs', rows: FILES_DOCS_ROWS, status: '2 entries in this directory.', state: 'success' });
  requireThat(docs.focusId === 'files-status', 'directory navigation must leave focus on the stable Files status');
  const docsSemantic = await assertSettledSemantic({ cdp, helper: semanticHelper,
    expectation: filesSemanticExpectation(presets, '2 entries in this directory.', 'success', semanticHelper.auditNoteNames),
    detail: 'Files subdirectory semantic acceptance failed' });
  const docsLayout = await assertFilesLayout(cdp, helper, width, `${item.name}-docs-${width}`);
  await screenshot(cdp, join(runDir, `${item.name}-${width}-docs.png`));

  await tabTo(cdp, '#files-list button[data-path="docs/nested"]');
  await key(cdp, 'Enter', 'Enter', 13);
  await waitForFilesState(cdp, 'success');
  const nested = await filesObservation(cdp);
  requireFilesListing(nested, { path: 'docs/nested', rows: FILES_NESTED_ROWS,
    status: '40 entries in this directory.', state: 'success' });
  requireThat(nested.focusId === 'files-status', 'long-list navigation must retain stable status focus');
  requireThat(nested.listTabIndex === '0' && nested.listScrollHeight > nested.listClientHeight,
    'a clipped Files list must be an explicit keyboard scroll stop');
  const nestedLayout = await assertFilesLayout(cdp, helper, width, `${item.name}-nested-${width}`);
  await screenshot(cdp, join(runDir, `${item.name}-${width}-nested.png`));
  await key(cdp, 'Tab', 'Tab', 9);
  requireThat(await cdp.evaluate(`document.activeElement?.id === 'files-list'`),
    'Tab from Files status must reach the clipped list before its rows');
  const nestedFocus = await assertFilesLayout(cdp, helper, width, `${item.name}-nested-focus-${width}`, true);
  await key(cdp, 'PageDown', 'PageDown', 34);
  await cdp.until(`document.querySelector('#files-list').scrollTop > 0`, 'Files list did not scroll from native PageDown');
  requireThat((await filesObservation(cdp)).listScrollTop > 0, 'Files list keyboard scroll must move the real scroller');

  await shiftTabTo(cdp, '#files-breadcrumbs button[data-path="docs"]');
  await key(cdp, 'Enter', 'Enter', 13);
  await waitForFilesState(cdp, 'success');
  requireThat((await filesObservation(cdp)).focusId === 'files-status', 'returning from the long list must restore status focus');
  await shiftTabTo(cdp, '#files-breadcrumbs button[data-path=""]');
  await key(cdp, 'Enter', 'Enter', 13);
  await waitForFilesState(cdp, 'success');
  const root = await filesObservation(cdp);
  requireFilesListing(root, { path: '', rows: FILES_ROOT.rows, status: FILES_ROOT.status, state: 'success' });
  requireThat(root.focusId === 'files-status', 'breadcrumb navigation must leave focus on the stable Files status');
  return { directoryKeyboardOpened: true, longListKeyboardScroll: true, breadcrumbKeyboardReturned: true,
    focusContrast: focused.metrics.focusContrast, nestedFocusContrast: nestedFocus.metrics.focusContrast,
    semantic: docsSemantic, layout: docsLayout.metrics, nestedLayout: nestedLayout.metrics };
}

export async function snapshot(cdp, helper, options) {
  const raw = await cdp.evaluate(`(${helper.captureDeviceUiSnapshot.toString()})(${JSON.stringify(options)})`);
  // Opt-in: the four headline checks must score the panel the browser actually painted in both
  // colour schemes. Capture the base snapshot first (so forced-colors/reduced-motion facts are
  // untouched), then emulate each scheme and serialize the extension helper. The finally always
  // clears media features, because a leaked preference would tint every later interaction case.
  if (options.captureA11yPair) {
    requireThat(typeof helper.captureA11yExtensionSnapshot === 'function', 'a11y extension helper unavailable');
    const pair = {};
    try {
      for (const scheme of ['light', 'dark']) {
        await cdp.send('Emulation.setEmulatedMedia', { media: 'screen', features: [{ name: 'prefers-color-scheme', value: scheme }] });
        pair[scheme] = await cdp.evaluate(`(${helper.captureA11yExtensionSnapshot.toString()})()`);
      }
    } finally {
      await cdp.send('Emulation.setEmulatedMedia', { features: [] });
    }
    raw.a11yExtension = pair;
  }
  if (process.env.SUMMRISE_A11Y_DUMP) {
    const label = String(options.caseName || cdp.interaction || 'snapshot').replace(/[^a-zA-Z0-9-]/g, '_');
    writeFileSync(`/tmp/a11y-${label}-${options.viewportWidth || 0}-${Date.now()}.json`, JSON.stringify(raw));
  }
  const result = helper.checkDeviceUiSnapshot(raw, options);
  requireThat(Array.isArray(result?.failures) && result.metrics, 'accessibility helper contract failed');
  return result;
}

export function requireAudit(checked, detail) {
  if (checked.failures.length) throw Object.assign(new Error(detail), { audit: checked });
}

export const closedSemanticTree = () => ({ schemaVersion: 1, captureError: 'semantic-capture-failed' });

async function evaluateSemanticTree(cdp, helper) {
  requireThat(typeof helper?.captureDeviceUiSemanticTree === 'function'
    && typeof helper?.checkDeviceUiSemanticTree === 'function'
    && typeof helper?.assertDeviceUiSemanticTree === 'function', 'semantic helper unavailable');
  try { return await cdp.evaluate(`(${helper.captureDeviceUiSemanticTree.toString()})()`); }
  catch { return closedSemanticTree(); }
}

export async function captureCaseSemantic({ cdp, helper, expectation, runDir, caseName, width, entry }) {
  const tree = await evaluateSemanticTree(cdp, helper);
  const validated = helper.checkDeviceUiSemanticTree(tree);
  requireThat(Array.isArray(validated?.failures), 'semantic helper contract failed');
  const failures = validated.failures.length ? validated.failures
    : helper.assertDeviceUiSemanticTree(tree, phoneScopedExpectation(tree, expectation)).failures;
  // An invalid tree may itself carry the sensitive field the validator rejected. Never persist it.
  const artifact = validated.failures.length ? closedSemanticTree() : tree;
  const file = `${caseName}-${width}.semantic.json`;
  writeFileSync(join(runDir, file), JSON.stringify(artifact, null, 2) + '\n');
  entry.semanticTree = file;
  entry.semanticFailures = failures;
  (entry.failures ||= []).push(...failures);
  if (failures.length) entry.status = 'fail';
  return { file, failures };
}

export async function assertSettledSemantic({ cdp, helper, expectation, detail }) {
  const tree = await evaluateSemanticTree(cdp, helper);
  const result = helper.assertDeviceUiSemanticTree(tree, phoneScopedExpectation(tree, expectation));
  requireThat(Array.isArray(result?.failures), 'semantic helper contract failed');
  if (result.failures.length) throw Object.assign(new Error(detail), { audit: { failures: result.failures } });
  return { semanticFailures: 0 };
}

// This is the existing per-boot form nonce contract. Device pages currently emit a bare inline
// copy script; requiring every script.nonce invented a different CSP contract. Never return values.

