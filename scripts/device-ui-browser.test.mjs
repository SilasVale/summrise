import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { Cdp, openBrowser, validateManifest } from './device-ui-browser.mjs';
import * as driver from './device-ui-browser.mjs';
import * as semantic from './device-ui-semantic.mjs';
import { adaptPanelSemanticExpectation } from './device-ui-browser.mjs';
import { auditNoteNames, panelMissingSessionExpectation, panelNormalExpectation, panelOperationsExpectation } from './device-ui-semantic.mjs';

const driverUrl = new URL('./device-ui-browser.mjs', import.meta.url);
// Architecture refactor R5 split scripts/device-ui-browser.mjs into
// scripts/browser/{chrome,cdp,expectations,scenarios}.mjs. Source-text checks
// below read the identical production bodies from their new homes.
const driverSource = ['./browser/chrome.mjs', './browser/cdp.mjs', './browser/expectations.mjs', './browser/scenarios.mjs']
  .map(relative => readFileSync(new URL(relative, import.meta.url), 'utf8')).join('\n');
const workspaceSource = readFileSync(new URL('../device/device/assets/panel-workspace.js', import.meta.url), 'utf8');
const cliOutput = mkdtempSync(join(tmpdir(), 'device-ui-browser-cli-tests-'));

// Test boundary after the R5 split: the helpers that used to be private to the
// single driver file are exported by their owning scripts/browser/* module
// (never by the entry re-export surface). Assemble the same `actions` namespace
// from those production modules; bodies are the production code, unchanged.
// No alternate driver, baseline source, or product page is supplied by these tests.
const actions = {
  ...(await import('./browser/cdp.mjs')),
  ...(await import('./browser/expectations.mjs')),
  ...(await import('./browser/scenarios.mjs')),
};

// The owned-Chrome shutdown tests below need this invocation's browser/profile
// handles. Formerly they rewrote the single-file source in memory; now the same
// one-line rewrite is applied to scripts/browser/cdp.mjs (openBrowser's home),
// written beside it so its './chrome.mjs' import resolves, imported, and removed.
let exposedCounter = 0;
async function importExposedOpenBrowser() {
  const cdpSource = readFileSync(new URL('./browser/cdp.mjs', import.meta.url), 'utf8');
  const exposedSource = cdpSource.replace('return { cdp, stop };', 'return { cdp, stop, browser, profile };');
  assert.notEqual(exposedSource, cdpSource, 'production openBrowser return must be exposable');
  const exposedPath = join(fileURLToPath(new URL('./browser/', import.meta.url)),
    `.exposed-openbrowser-${process.pid}-${++exposedCounter}.mjs`);
  writeFileSync(exposedPath, exposedSource);
  try { return await import(pathToFileURL(exposedPath).href); }
  finally { rmSync(exposedPath, { force: true }); }
}

// Execute the exact production disclosure acceptance block, including its focused
// remote-object checks, connected/focus wait, exception checks and finally release.
const disclosureStart = driverSource.indexOf("        const selector = 'details > summary';");
const disclosureEnd = driverSource.indexOf('\n      });', disclosureStart);
assert.ok(disclosureStart >= 0 && disclosureEnd > disclosureStart, 'production keyboard action must be extractable');
const AsyncFunction = Object.getPrototypeOf(async function () {}).constructor;
const exerciseDisclosure = new AsyncFunction('cdp', 'tabTo', 'key', 'requireThat', driverSource.slice(disclosureStart, disclosureEnd));

function runCli(args, env = {}) {
  return spawnSync(process.execPath, [fileURLToPath(driverUrl), ...args], {
    encoding: 'utf8', timeout: 15000,
    env: { ...process.env, ...env, NODE_OPTIONS: '' },
  });
}

// Infrastructure fixtures only: native Chrome documents, CDP and loopback HTTP.
// They prove driver mechanics, not Rust product rendering, UI acceptance or hardware.
async function withBrowser(action) {
  const browser = await openBrowser();
  try {
    assert.ok(browser.cdp instanceof Cdp, 'use the public production transport');
    return await action(browser.cdp);
  } finally {
    await browser.stop();
  }
}

async function documentFixture(cdp, html) {
  // Opaque data URLs cannot follow their own fragment link in Chrome. about:blank
  // preserves native skip-link activation for these owned infrastructure documents.
  await cdp.send('Page.navigate', { url: 'about:blank' });
  const tree = await cdp.send('Page.getFrameTree');
  await cdp.send('Page.setDocumentContent', { frameId: tree.frameTree.frame.id, html });
}

async function startWorkspace(cdp, { browserVisible = false, endDisabled = true, fetchSetup = '' } = {}) {
  await documentFixture(cdp, `<!doctype html><title>workspace behavior</title>
    <meta name="summrise-panel" content="test-panel-auth">
    <select id="session-select"><option value="machine">Machine work</option><option value="session-a" selected>session-a</option></select>
    <section id="workspace-events">
      <p class="workspace-counts"><span>1 call</span><span>0 failures</span><span>0 refused</span></p>
      <ol class="workspace-event-list"><li class="workspace-event" data-event-id="1" data-event-key="boot-a:1" data-group="terminal" data-status="ok">
        <time class="workspace-event-time">10:00:00</time>
        <div class="workspace-event-summary"><span class="workspace-event-group">Terminal</span><p>Ran the fixture</p></div>
        <span class="chip ok">Done</span>
        <details class="workspace-event-evidence"><dl>
          <dt>Tool</dt><dd data-evidence="tool">terminal.write</dd>
          <dt>Arguments</dt><dd data-evidence="arguments">command=fixture</dd>
          <dt>Outcome</dt><dd data-evidence="outcome">exit 0</dd>
          <dt hidden>Transaction</dt><dd data-evidence="transaction" hidden>not recorded</dd>
        </dl></details>
      </li></ol>
    </section>
    <span id="workspace-status" class="chip ok">Live</span>
    <button id="follow-current" aria-pressed="true">Follow current</button>
    <div id="live-tabs">
      <button id="terminal-tab" data-view="terminal" aria-selected="${browserVisible ? 'false' : 'true'}">Terminal</button>
      <button id="browser-tab" data-view="browser" aria-selected="${browserVisible ? 'true' : 'false'}">Browser</button>
      <button id="files-tab" data-view="files" aria-selected="false">Files</button>
      <button id="ops-tab" data-view="operations" aria-selected="false">Operations</button>
    </div>
    <section id="terminal-pane" ${browserVisible ? 'hidden' : ''} data-session="session-a"></section>
    <section id="browser-pane" ${browserVisible ? '' : 'hidden'}>
      <select id="browser-targets"></select>
      <input id="browser-address" value="https://old.test">
      <button id="browser-open">Open new tab</button>
      <button id="browser-navigate">Navigate</button>
      <button id="browser-close">Close tab</button>
      <button id="browser-stop">Stop browser</button>
      <p id="browser-operation">Browser idle</p>
      <img id="browser-frame" hidden alt="frame">
      <p id="browser-placeholder">Choose a tab</p>
      <p id="browser-status">No browser action yet.</p>
      <p id="browser-frame-time">No frame received.</p>
    </section>
    <section id="files-pane" hidden><nav id="files-breadcrumbs"></nav><p id="files-status">Loading workspace files…</p><button id="files-retry" hidden>Retry files</button><ul id="files-list" hidden></ul></section>
    <section id="ops-pane" hidden><p id="ops-status">Loading operations…</p><ul id="ops-list" aria-label="Operations" hidden></ul></section>
    <button id="session-end" data-session="session-a" ${endDisabled ? 'disabled' : ''}>End work session</button>`);
  await cdp.until("!!document.querySelector('#session-end')", 'workspace fixture did not finish parsing');
  await cdp.evaluate(`(() => {
    window.__workspaceErrors = [];
    window.addEventListener('error', event => window.__workspaceErrors.push(event.message));
    window.__confirmMessages = [];
    window.__confirmAnswer = false;
    window.confirm = message => { window.__confirmMessages.push(message); return window.__confirmAnswer; };
    ${fetchSetup}
    ${workspaceSource}
  })()`);
}

function withDeadline(promise, detail) {
  let timer;
  const deadline = new Promise((resolve, reject) => {
    timer = setTimeout(() => reject(new Error(detail)), 5000);
  });
  return Promise.race([promise, deadline]).finally(() => clearTimeout(timer));
}

function semanticNode(id, role, name, state = {}, parentId = 'main') {
  return {
    id, ...(parentId === null ? {} : { parentId }), role, name,
    selected: null, pressed: null, expanded: null, disabled: false, hidden: false, focusable: false,
    live: null, level: null, ...state,
  };
}

function activitySemanticTree() {
  return {
    schemaVersion: 1,
    route: { path: '/__ui-fixtures/activity-working' },
    viewport: { width: 390, height: 844 },
    focus: null,
    nodes: [
      semanticNode('main', 'main', '', {}, null),
      semanticNode('goal', 'heading', 'Make the machine work visible', { level: 1 }),
    ],
  };
}

test('visual semantic capture writes and attaches a validated case artifact without bypassing existing gates', async t => {
  const runDir = mkdtempSync(join(tmpdir(), 'device-ui-semantic-driver-'));
  t.after(() => rmSync(runDir, { recursive: true, force: true }));
  const tree = activitySemanticTree();
  const entry = { status: 'running', failures: [{ check: 'existing-layout', detail: 'retained' }] };
  const result = await driver.captureCaseSemantic({
    cdp: { evaluate: async () => tree }, helper: semantic, runDir,
    caseName: 'activity-working', width: 390, entry,
    expectation: {
      required: [{ role: 'main', count: 1 }, { role: 'heading', name: 'Make the machine work visible', level: 1 }],
      forbidden: [],
    },
  });
  const file = 'activity-working-390.semantic.json';
  assert.deepEqual(result, { file, failures: [] });
  assert.equal(entry.semanticTree, file);
  assert.deepEqual(entry.semanticFailures, []);
  assert.equal(entry.status, 'running', 'semantic success must not erase an existing gate failure');
  assert.deepEqual(entry.failures, [{ check: 'existing-layout', detail: 'retained' }]);
  assert.deepEqual(JSON.parse(readFileSync(join(runDir, file), 'utf8')), tree);
});

test('invalid visual semantic trees fail the case and replace unsafe artifacts with the closed shape', async t => {
  const runDir = mkdtempSync(join(tmpdir(), 'device-ui-semantic-driver-'));
  t.after(() => rmSync(runDir, { recursive: true, force: true }));
  const payload = 'token=never-write-this';
  const tree = activitySemanticTree();
  tree.nodes[1].name = payload;
  const entry = { status: 'running', failures: [] };
  const result = await driver.captureCaseSemantic({
    cdp: { evaluate: async () => tree }, helper: semantic, runDir,
    caseName: 'activity-working', width: 390, entry,
    expectation: { required: [{ role: 'main', count: 1 }], forbidden: [] },
  });
  assert.equal(entry.status, 'fail');
  assert.ok(result.failures.some(failure => failure.check === 'sensitive-text'));
  assert.equal(JSON.stringify(result.failures).includes(payload), false);
  const artifact = readFileSync(join(runDir, result.file), 'utf8');
  assert.deepEqual(JSON.parse(artifact), { schemaVersion: 1, captureError: 'semantic-capture-failed' });
  assert.equal(artifact.includes(payload), false);
  assert.deepEqual(entry.failures, result.failures);
});

test('settled semantic assertions accept a valid tree and report only private failures', async () => {
  const expectation = { required: [{ role: 'main', count: 1 }], forbidden: [] };
  assert.deepEqual(await driver.assertSettledSemantic({
    cdp: { evaluate: async () => activitySemanticTree() }, helper: semantic, expectation,
    detail: 'settled semantic acceptance failed',
  }), { semanticFailures: 0 });

  const payload = 'token=never-report-this';
  const tree = activitySemanticTree();
  tree.nodes[1].name = payload;
  await assert.rejects(driver.assertSettledSemantic({
    cdp: { evaluate: async () => tree }, helper: semantic, expectation,
    detail: 'settled semantic acceptance failed',
  }), error => {
    assert.equal(error.message, 'settled semantic acceptance failed');
    assert.ok(error.audit.failures.some(failure => failure.check === 'sensitive-text'));
    assert.equal(JSON.stringify(error.audit).includes(payload), false);
    return true;
  });
});

test('panel semantic adaptation asserts Machine selection and Follow off without weakening the opposite states', () => {
  const followOn = { role: 'button', name: 'Following live', pressed: true, hidden: false };
  const machine = { role: 'option', name: 'Unattributed work', selected: true, hidden: false };
  const expectation = driver.adaptPanelSemanticExpectation({ required: [followOn], forbidden: [machine] }, {
    selection: 'machine', follow: false,
  });
  const tree = {
    schemaVersion: 1, route: { path: '/panel' }, viewport: { width: 1280, height: 900 }, focus: null,
    nodes: [
      semanticNode('session', 'combobox', 'Activity filter', {}, null),
      semanticNode('machine-option', 'option', 'Unattributed work', { selected: true }, 'session'),
      semanticNode('follow', 'button', 'Follow live', { pressed: false }, 'session'),
    ],
  };
  assert.deepEqual(semantic.assertDeviceUiSemanticTree(tree, expectation), { failures: [] });
});

test('settled Browser semantic adaptation requires both live status regions without freezing transient copy', () => {
  const expectation = driver.adaptPanelSemanticExpectation({
    required: [
      { role: 'status', name: 'Browser idle', live: 'polite', hidden: false },
      { role: 'status', name: 'No browser action yet.', live: 'polite', hidden: false },
    ],
    forbidden: [],
  }, { settledBrowser: true });
  const tree = {
    schemaVersion: 1, route: { path: '/panel' }, viewport: { width: 1280, height: 900 }, focus: null,
    nodes: [
      semanticNode('browser-pane', 'tabpanel', 'Browser', {}, null),
      semanticNode('browser-operation', 'status', 'Opening the controlled page', { live: 'polite' }, 'browser-pane'),
      semanticNode('browser-status', 'status', 'Browser targets listed.', { live: 'polite' }, 'browser-pane'),
    ],
  };
  assert.deepEqual(semantic.assertDeviceUiSemanticTree(tree, expectation), { failures: [] });
});

async function withNetworkFixture(action) {
  const server = createServer((request, response) => {
    if (request.url === '/boot') {
      response.setHeader('content-type', 'text/html');
      response.end('<!doctype html><title>new document</title><script>window.bootSeen=false;fetch("/api/terminal/boot/read").then(response=>response.json()).then(value=>bootSeen=value.boundary===true)</script>');
      return;
    }
    const document = request.url === '/';
    response.setHeader('content-type', document ? 'text/html' : 'application/json');
    response.end(document
      ? '<!doctype html><title>Fetch ownership infrastructure only</title>'
      : JSON.stringify({ text: 'fixture', cursor: 1, alive: true }));
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const base = 'http://127.0.0.1:' + server.address().port;
  try {
    await withBrowser(async cdp => {
      const network = await actions.installNetworkBoundary(cdp, base);
      network.visualFixture = false;
      await cdp.send('Page.navigate', { url: base + '/' });
      await cdp.until("document.readyState==='complete' && document.title==='Fetch ownership infrastructure only'", 'loopback document did not load');
      await action(cdp, network, base);
    });
  } finally {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
}

async function withSecondOrigin(action) {
  let httpHits = 0;
  let wsHits = 0;
  const server = createServer((request, response) => {
    httpHits += 1;
    response.setHeader('access-control-allow-origin', '*');
    response.end('owned second origin');
  });
  server.on('upgrade', (request, socket) => {
    wsHits += 1;
    socket.end('HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n');
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const base = 'http://127.0.0.1:' + server.address().port;
  try {
    await action(base, () => ({ httpHits, wsHits }));
  } finally {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
}

async function foreignRequest(cdp, url, websocket = false) {
  const expression = websocket
    ? `window.foreignDone=false;{const socket=new WebSocket(${JSON.stringify(url.replace('http:', 'ws:'))});socket.onerror=()=>foreignDone=true;socket.onopen=()=>{foreignDone=true;socket.close();}}`
    : `window.foreignDone=false;void fetch(${JSON.stringify(url)}).catch(()=>null).finally(()=>foreignDone=true)`;
  await cdp.evaluate(expression);
  await cdp.until('foreignDone===true', 'the foreign request was neither refused nor completed');
}

// Static, no-browser module-graph check for the R5 split: a name exported by one
// scripts/browser module can be used by another without an import, and neither
// node --check nor importing the module catches it because the use sits inside a
// function body (26659e3c fixed exactly that for openedPageLabelMatches and
// FILES_DOCS_ROWS). So parse imports and exports as text and compare the sets.

// Strip comments, string literals and template text while keeping template
// `${...}` expressions as code, so an identifier scan cannot match prose.
function codeOnly(source) {
  let out = '';
  let i = 0;
  const stack = [{ kind: 'code', templateExpression: false, depth: 0 }];
  while (i < source.length) {
    const frame = stack[stack.length - 1];
    const c = source[i];
    if (frame.kind === 'template') {
      if (c === '\\') { out += '  '; i += 2; continue; }
      if (c === '`') { stack.pop(); out += ' '; i += 1; continue; }
      if (c === '$' && source[i + 1] === '{') {
        stack.push({ kind: 'code', templateExpression: true, depth: 0 });
        out += '  ';
        i += 2;
        continue;
      }
      out += c === '\n' ? '\n' : ' ';
      i += 1;
      continue;
    }
    if (c === '/' && source[i + 1] === '/') {
      while (i < source.length && source[i] !== '\n') { out += ' '; i += 1; }
      continue;
    }
    if (c === '/' && source[i + 1] === '*') {
      i += 2;
      out += '  ';
      while (i < source.length && !(source[i] === '*' && source[i + 1] === '/')) {
        out += source[i] === '\n' ? '\n' : ' ';
        i += 1;
      }
      if (i < source.length) { out += '  '; i += 2; }
      continue;
    }
    if (c === "'" || c === '"') {
      const quote = c;
      out += ' ';
      i += 1;
      while (i < source.length) {
        if (source[i] === '\\') { out += '  '; i += 2; continue; }
        const d = source[i];
        out += d === '\n' ? '\n' : ' ';
        i += 1;
        if (d === quote) break;
      }
      continue;
    }
    if (c === '`') {
      stack.push({ kind: 'template' });
      out += ' ';
      i += 1;
      continue;
    }
    if (frame.templateExpression) {
      if (c === '{') { frame.depth += 1; out += c; i += 1; continue; }
      if (c === '}') {
        if (frame.depth === 0) { stack.pop(); out += ' '; i += 1; continue; }
        frame.depth -= 1;
        out += c;
        i += 1;
        continue;
      }
    }
    out += c;
    i += 1;
  }
  return out;
}

function parseImportClause(clause) {
  const bindings = [];
  let rest = clause.trim();
  const braces = rest.match(/\{([\s\S]*?)\}/);
  if (braces) {
    for (const item of braces[1].split(',')) {
      const text = item.trim();
      if (!text) continue;
      const [imported, local = imported] = text.split(/\s+as\s+/).map(part => part.trim());
      bindings.push({ imported, local, kind: 'named' });
    }
    rest = (rest.slice(0, braces.index) + ' ' + rest.slice(braces.index + braces[0].length)).trim();
  }
  const namespace = rest.match(/\*\s+as\s+([\w$]+)/);
  if (namespace) {
    bindings.push({ imported: '*', local: namespace[1], kind: 'namespace' });
    rest = rest.replace(namespace[0], '').trim();
  }
  rest = rest.replace(/,/g, ' ').trim();
  if (rest) bindings.push({ imported: 'default', local: rest, kind: 'default' });
  return bindings;
}

function moduleImports(source) {
  const imports = [];
  for (const match of source.matchAll(/^import\s+([^;]*?)\s+from\s+(['"])([^'"]+)\2\s*;?/gm)) {
    imports.push({ specifier: match[3], bindings: parseImportClause(match[1]) });
  }
  for (const match of source.matchAll(/^import\s+(['"])([^'"]+)\1\s*;?/gm)) {
    imports.push({ specifier: match[2], bindings: [] });
  }
  return imports;
}

function moduleExports(source) {
  const names = new Set();
  const reExports = [];
  const starReExports = [];
  for (const match of source.matchAll(/^export\s+(?:async\s+)?(?:const|let|var|function\*?|class)\s+([\w$]+)/gm)) names.add(match[1]);
  for (const match of source.matchAll(/^export\s*\{([\s\S]*?)\}\s*(?:from\s+(['"])([^'"]+)\2)?/gm)) {
    const from = match[3] || null;
    for (const item of match[1].split(',')) {
      const text = item.trim();
      if (!text) continue;
      const [imported, exported = imported] = text.split(/\s+as\s+/).map(part => part.trim());
      names.add(exported);
      if (from) reExports.push({ imported, exported, from });
    }
  }
  for (const match of source.matchAll(/^export\s+\*\s+from\s+(['"])([^'"]+)\1/gm)) starReExports.push(match[2]);
  if (/^export\s+default\b/m.test(source)) names.add('default');
  return { names, reExports, starReExports };
}

function siblingFile(specifier) {
  const match = specifier.match(/^\.\/(.+\.mjs)$/);
  return match ? match[1] : null;
}

function resolvedExports(fileName, files, ancestors = new Set()) {
  const result = new Set();
  if (ancestors.has(fileName)) return result;
  const next = new Set(ancestors).add(fileName);
  const parsed = moduleExports(files[fileName]);
  for (const name of parsed.names) result.add(name);
  for (const reExport of parsed.reExports) {
    const target = siblingFile(reExport.from);
    if (!target || !files[target]) continue;
    if (resolvedExports(target, files, next).has(reExport.imported)) result.add(reExport.exported);
  }
  for (const specifier of parsed.starReExports) {
    const target = siblingFile(specifier);
    if (!target || !files[target]) continue;
    for (const name of resolvedExports(target, files, next)) result.add(name);
  }
  return result;
}

function localDeclarations(code) {
  const names = new Set();
  for (const match of code.matchAll(/\b(?:const|let|var)\s+([\w$]+)/g)) names.add(match[1]);
  for (const match of code.matchAll(/\b(?:async\s+)?function\s*\*?\s*([\w$]+)/g)) names.add(match[1]);
  for (const match of code.matchAll(/\bclass\s+([\w$]+)/g)) names.add(match[1]);
  for (const match of code.matchAll(/\b(?:const|let|var)\s*\{([^}]*)\}/g)) {
    for (const item of match[1].split(',')) {
      const text = item.trim().replace(/=.*$/s, '').trim();
      if (!text) continue;
      const local = (text.split(':').pop() || text).trim().replace(/^\.\.\./, '');
      if (/^[\w$]+$/.test(local)) names.add(local);
    }
  }
  for (const match of code.matchAll(/\b(?:const|let|var)\s*\[([^\]]*)\]/g)) {
    for (const item of match[1].split(',')) {
      const local = item.trim().replace(/=.*$/s, '').trim().replace(/^\.\.\./, '');
      if (/^[\w$]+$/.test(local)) names.add(local);
    }
  }
  return names;
}

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// Module-scope declarations only: a nested local (a parameter, a loop variable)
// is not a name another module could mean, and treating it as one floods the
// check with false positives. The R5 regression was a helper defined at module
// scope but never exported, which an export-only candidate set can never see.
function moduleDeclarations(code) {
  const names = new Set();
  for (const line of code.split('\n')) {
    if (!line || /^\s/.test(line)) continue;
    const simple = line.match(/^(?:export\s+)?(?:async\s+)?(?:const|let|var|function\*?|class)\s+([\w$]+)/);
    if (simple) names.add(simple[1]);
    const destructured = line.match(/^(?:export\s+)?(?:const|let|var)\s*[\[{]([^\]}]*)/);
    if (!destructured) continue;
    for (const item of destructured[1].split(',')) {
      const text = item.trim().replace(/=.*$/s, '').trim();
      if (!text) continue;
      const local = (text.split(':').pop() || text).trim().replace(/^\.\.\./, '');
      if (/^[\w$]+$/.test(local)) names.add(local);
    }
  }
  return names;
}

function importConsistencyProblems(files) {
  const problems = [];
  const exportSets = new Map(Object.keys(files).map(name => [name, resolvedExports(name, files)]));
  const declared = Object.values(files).flatMap(source => [...moduleDeclarations(codeOnly(source))]);
  const candidates = new Set([...exportSets.values()].flatMap(names => [...names]).concat(declared).filter(name => name !== 'default'));
  for (const [fileName, source] of Object.entries(files)) {
    const imports = moduleImports(source);
    const imported = new Set(imports.flatMap(entry => entry.bindings.map(binding => binding.local)));
    const seen = new Set();
    for (const entry of imports) {
      for (const binding of entry.bindings) {
        if (seen.has(binding.local)) problems.push(`${fileName} imports ${binding.local} more than once`);
        seen.add(binding.local);
      }
      const target = siblingFile(entry.specifier);
      if (!target || !files[target]) continue;
      const exported = exportSets.get(target);
      for (const binding of entry.bindings) {
        if (binding.kind === 'namespace') continue;
        if (!exported.has(binding.imported)) {
          problems.push(`${fileName} imports ${binding.imported} from ${entry.specifier} but ${target} does not export it`);
        }
      }
    }
    const code = codeOnly(source);
    const defined = localDeclarations(code);
    for (const name of candidates) {
      if (imported.has(name) || defined.has(name)) continue;
      if (new RegExp(`(?<![\\w$.])${escapeRegExp(name)}(?![\\w$])`).test(code)) {
        problems.push(`${fileName} uses ${name} without importing or defining it`);
      }
    }
  }
  // A duplicated import repeats the same missing-export problem; report each cause once.
  return [...new Set(problems)];
}

test('browser modules import every name they use and export every name they import', () => {
  const dir = fileURLToPath(new URL('./browser/', import.meta.url));
  const files = Object.fromEntries(readdirSync(dir)
    .filter(name => name.endsWith('.mjs') && !name.startsWith('.'))
    .map(name => [name, readFileSync(join(dir, name), 'utf8')]));
  assert.deepEqual(Object.keys(files).sort(), ['cdp.mjs', 'chrome.mjs', 'expectations.mjs', 'scenarios.mjs']);
  assert.deepEqual(importConsistencyProblems(files), []);

  // The check earns its keep only if it still catches the R5 regression it was
  // written for: expectations exports openedPageLabelMatches, scenarios uses it.
  const fixture = {
    'expectations.mjs': 'export const openedPageLabelMatches = () => true;\n',
    'scenarios.mjs': "import { other } from './expectations.mjs';\nimport { other } from './expectations.mjs';\nconst label = openedPageLabelMatches('a', 'b');\n",
  };
  assert.deepEqual(importConsistencyProblems(fixture).sort(), [
    'scenarios.mjs imports other from ./expectations.mjs but expectations.mjs does not export it',
    'scenarios.mjs imports other more than once',
    'scenarios.mjs uses openedPageLabelMatches without importing or defining it',
  ]);

  // The actual R5 shape: expectations defines a helper and a constant at module
  // scope without exporting them, and scenarios uses both without importing
  // them. An export-only candidate set reports nothing here and lets the
  // regression through, which is exactly what happened on 0717a91b.
  const unexportedFixture = {
    'expectations.mjs': 'function openedPageLabelMatches() { return true; }\nconst FILES_DOCS_ROWS = 3;\n',
    'scenarios.mjs': 'export const filesDocs = () => [FILES_DOCS_ROWS, openedPageLabelMatches()];\n',
  };
  assert.deepEqual(importConsistencyProblems(unexportedFixture).sort(), [
    'scenarios.mjs uses FILES_DOCS_ROWS without importing or defining it',
    'scenarios.mjs uses openedPageLabelMatches without importing or defining it',
  ]);
});

test('CLI help works without an installed browser', () => {
  const result = runCli(['--help'], { CHROME: join(cliOutput, 'no-browser') });
  assert.equal(result.status, 0);
  assert.match(result.stdout, /--base-url.*--out/);
});

test('CLI rejects an external origin before creating output or opening a browser', () => {
  const out = join(cliOutput, 'external-origin-must-not-create');
  const result = runCli(['--base-url', 'https://example.com', '--out', out]);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /loopback/);
  assert.equal(existsSync(out), false);
});

test('missing required CLI arguments fail with usage', () => {
  const result = runCli([]);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /usage:/);
});

test('an explicit unavailable browser exits 2 and cannot become a green skip', () => {
  const out = join(cliOutput, 'missing-browser-output');
  const result = runCli(['--base-url', 'http://127.0.0.1:1', '--out', out], {
    CHROME: join(cliOutput, 'no-such-browser'),
  });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /Chromium/);
  assert.equal(existsSync(out), false);
});

test('browser discovery keeps an explicit override authoritative and prefers the newest Playwright Chromium', () => {
  const cacheRoot = join(cliOutput, 'ms-playwright');
  for (const revision of ['chromium-1255', 'chromium-1300']) {
    mkdirSync(join(cacheRoot, revision, 'chrome-linux64'), { recursive: true });
    writeFileSync(join(cacheRoot, revision, 'chrome-linux64', 'chrome'), '');
  }
  const candidates = driver.browserCandidates({}, { cacheRoot });
  assert.equal(candidates[0], join(cacheRoot, 'chromium-1300', 'chrome-linux64', 'chrome'), 'the newest cached revision is tried first');
  assert.ok(candidates.indexOf(join(cacheRoot, 'chromium-1255', 'chrome-linux64', 'chrome')) < candidates.indexOf('google-chrome'), 'a cached Chromium is tried before the PATH browser');
  assert.ok(candidates.includes('google-chrome'), 'the PATH candidates remain the portable fallback');
  assert.deepEqual(driver.browserCandidates({ CHROME: '/explicit/chrome' }, { cacheRoot }), ['/explicit/chrome'],
    'an explicit browser is never silently replaced, even when it is unavailable');
  assert.deepEqual(driver.browserCandidates({}, { cacheRoot: join(cliOutput, 'absent-cache') }),
    ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser'], 'a host without Playwright keeps the PATH order');
});

test('the browser profile root uses roomy tmpfs and falls back to the temporary directory', () => {
  const realTmp = realpathSync(tmpdir());
  const roomy = () => ({ bavail: 1_000_000, bsize: 4096 });
  assert.equal(driver.browserProfileRoot({ statfs: roomy, access: () => {} }), '/dev/shm');
  assert.equal(driver.browserProfileRoot({ statfs: () => ({ bavail: 16_000, bsize: 4096 }), access: () => {} }), realTmp,
    'a 64 MB container /dev/shm stays on the temporary directory');
  assert.equal(driver.browserProfileRoot({ statfs: () => { throw new Error('ENOENT'); }, access: () => {} }), realTmp);
  assert.equal(driver.browserProfileRoot({ statfs: roomy, access: () => { throw new Error('EACCES'); } }), realTmp);
  assert.deepEqual(driver.browserSharedMemoryArgs('/dev/shm'), [], 'tmpfs shared memory needs no disk workaround');
  assert.deepEqual(driver.browserSharedMemoryArgs(realTmp), ['--disable-dev-shm-usage'], 'a disk profile keeps the container workaround');
});

test('Files root fixture expectations include the Unix-only other row only where seeded', () => {
  assert.equal(typeof driver.filesRootExpectation, 'function', 'platform-aware Files root expectations must exist');
  const unix = driver.filesRootExpectation('linux');
  const windows = driver.filesRootExpectation('win32');
  assert.deepEqual(unix.rows.map(row => row.name), ['README.md', 'docs', 'empty', 'workspace-link']);
  assert.equal(unix.status, '4 entries in this directory.');
  assert.deepEqual(windows.rows.map(row => row.name), ['README.md', 'docs', 'empty']);
  assert.equal(windows.status, '3 entries in this directory.');
});

test('manifest validation preserves opaque metadata and rejects escaped origins or incomplete matrices', () => {
  const cases = [
    'panel-normal', 'panel-first', 'panel-empty', 'panel-unreadable', 'panel-bounded-long',
    'panel-workspace-working', 'panel-workspace-machine', 'panel-workspace-empty',
    'panel-workspace-browser', 'panel-workspace-files', 'panel-workspace-bounded-long',
    'activity-working', 'activity-refused', 'activity-closed-failure', 'activity-aborted',
    'activity-orphan', 'activity-no-goal', 'activity-no-session-empty',
    'activity-no-session-recorded', 'activity-unreadable', 'activity-multi-long',
    'activity-missing-session',
  ].map(name => ({ name, url: '/__ui-fixtures/' + name, kind: name.startsWith('panel') ? 'panel' : 'activity' }));
  const manifest = { cases, live: { panel: '/panel', root: '/', activity: '/activity' }, future: { opaque: true } };
  assert.equal(validateManifest(manifest, 'http://127.0.0.1:1').future.opaque, true);
  assert.throws(() => validateManifest({ ...manifest, cases: cases.slice(1) }, 'http://127.0.0.1:1'), /matrix/);
  assert.throws(() => validateManifest({ ...manifest, cases: [{ ...cases[0], url: '//example.com/' }, ...cases.slice(1)] }, 'http://127.0.0.1:1'), /relative/);
  assert.throws(() => validateManifest({ ...manifest, live: { ...manifest.live, panel: '/\\example.com/' } }, 'http://127.0.0.1:1'), /relative/);
});

test('workspace fixture view carries the SSR v1 event identity', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, `<!doctype html><title>workspace fixture identity</title>
      <select id="session-select"><option value="machine" selected>Machine work</option></select>
      <section id="workspace-events">
        <p class="workspace-counts"><span>1 call</span><span>0 failures</span><span>0 refused</span></p>
        <ol><li data-event-id="7" data-event-key="boot-a:7" data-group="terminal" data-status="ok">
          <time class="workspace-event-time" datetime="2026-11-28T10:00:00.000Z">10:00:00</time>
          <div class="workspace-event-summary"><p>Ran the fixture</p></div>
          <details class="workspace-event-evidence"><dl><dt>Tool</dt><dd>terminal.write</dd></dl></details>
        </li></ol>
      </section>`);
    const view = await cdp.evaluate(`(${actions.workspaceFixtureView.toString()})()`);
    assert.equal(view.schema_version, 1);
    assert.equal(view.events[0].source_boot, 'boot-a');
    assert.equal(view.events[0].key, 'boot-a:7');
    assert.equal(view.events[0].id, 7);
  });
});

test('workspace acceptance observation reads real rows, raw status, Follow and visible pane state', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, `<!doctype html><title>workspace observation</title>
      <span id="workspace-status" class="chip">Live</span>
      <button id="follow-current" aria-pressed="true">Follow current</button>
      <div id="live-tabs"><button data-view="terminal" aria-selected="true">Terminal</button><button data-view="browser" aria-selected="false">Browser</button><button data-view="files" aria-selected="false">Files</button></div>
      <section id="terminal-pane"></section><section id="browser-pane" hidden></section><section id="files-pane" hidden></section>
      <section id="workspace-events"><ol><li data-event-id="42" data-group="terminal" data-status="running" data-session="session-a" data-txn="txn-a">
        <time class="workspace-event-time">10:00:01</time>
        <div class="workspace-event-summary"><span class="workspace-event-group">Terminal</span><p>Ran cargo test</p></div>
        <span class="chip">Working</span>
        <details class="workspace-event-evidence"><dl><dt>Tool</dt><dd>terminal.exec</dd><dt>Arguments</dt><dd>command=cargo test</dd><dt>Outcome</dt><dd>still running</dd><dt>Transaction</dt><dd>txn-a</dd></dl></details>
      </li></ol></section>`);
    assert.equal(typeof actions.workspaceObservation, 'function', 'workspace acceptance observer must exist');
    assert.deepEqual(await actions.workspaceObservation(cdp), {
      rows: [{ id: '42', group: 'terminal', status: 'running', label: 'Working', time: '10:00:01',
        summary: 'Ran cargo test', tool: 'terminal.exec', args: 'command=cargo test', outcome: 'still running',
        session: 'session-a', txn: 'txn-a', disclosureCount: 1 }],
      disclosureCount: 1, duplicateIds: 0, follow: true, view: 'terminal', terminalHidden: false, browserHidden: true, filesHidden: true, status: 'Live',
    });
  });
});

test('browser acceptance observation reads selected target, frame provenance and fallback label', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, `<!doctype html><title>browser observation</title>
      <select id="browser-targets"><option value="target-a">A — https://a.test</option><option value="target-b" selected>B — https://b.test</option></select>
      <input id="browser-address" value="https://b.test">
      <section id="browser-pane"><img id="browser-frame" data-target="target-b" data-stream="false" src="data:image/jpeg;base64,ZnJhbWU=">
      <p id="browser-operation">Navigated the AI page</p><p id="browser-status">Screenshot fallback</p><p id="browser-frame-time">Last frame 10:00:02</p></section>`);
    assert.equal(typeof actions.browserObservation, 'function', 'browser acceptance observer must exist');
    assert.deepEqual(await actions.browserObservation(cdp), {
      targets: [{ value: 'target-a', label: 'A — https://a.test' }, { value: 'target-b', label: 'B — https://b.test' }],
      selectedTarget: 'target-b', address: 'https://b.test', paneHidden: false,
      frameTarget: 'target-b', frameSource: 'data:image/jpeg;base64,ZnJhbWU=', stream: 'false',
      operation: 'Navigated the AI page', status: 'Screenshot fallback', lastFrame: 'Last frame 10:00:02',
    });
  });
});

test('Files acceptance observation reads verified breadcrumbs, bounded rows, state, retry, and privacy', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, `<!doctype html><title>Files observation</title>
      <section id="files-pane" data-path="docs">
        <nav id="files-breadcrumbs" aria-label="Workspace breadcrumbs">
          <button data-path="">workspace</button><button data-path="docs" aria-current="page" disabled>docs</button>
        </nav>
        <p id="files-status" role="status" data-state="refused">Files refused: the path must stay inside the workspace.</p>
        <button id="files-retry">Retry files</button>
        <ul id="files-list" aria-label="Workspace files" hidden></ul>
      </section>`);
    assert.equal(typeof actions.filesObservation, 'function', 'Files acceptance observer must exist');
    assert.deepEqual(await actions.filesObservation(cdp), {
      paneHidden: false, path: 'docs', focusId: '',
      breadcrumbs: [
        { label: 'workspace', path: '', current: null, disabled: false },
        { label: 'docs', path: 'docs', current: 'page', disabled: true },
      ],
      rows: [], directoryPaths: [], status: 'Files refused: the path must stay inside the workspace.',
      state: 'refused', retryHidden: false, listHidden: true, listTabIndex: null,
      listScrollHeight: 0, listClientHeight: 0, listScrollTop: 0, privacy: true,
    });
  });
});

test('Files diff acceptance observation reads pane state without any diff content', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, `<!doctype html><title>diff observation</title>
      <section id="workspace-events">
        <div class="workspace-event">
          <div class="workspace-event-summary"><button id="file-diff" class="files-diff-button" data-path="note.md" data-session="work-a">Show what changed</button></div>
          <details class="workspace-event-evidence"><dl><dt>Tool</dt><dd data-evidence="tool">files.write</dd><dt>Arguments</dt><dd data-evidence="arguments">path=note.md</dd></dl></details>
        </div>
        <div class="workspace-event">
          <details class="workspace-event-evidence"><dl><dt>Tool</dt><dd data-evidence="tool">runs.exec</dd><dt>Arguments</dt><dd data-evidence="arguments">command=inspect</dd></dl></details>
        </div>
      </section>
      <section id="files-pane">
        <section id="file-diff-pane">
          <p id="file-diff-status" role="status" data-state="success">Workspace diff ready.</p>
          <button id="file-diff-close">Close diff</button>
          <pre id="file-diff-text">+ secret diff body line</pre>
        </section>
      </section>`);
    const observed = await driver.filesDiffObservation(cdp);
    assert.deepEqual(observed.rows, [
      { tool: 'files.write', hasPath: true, buttons: 1 },
      { tool: 'runs.exec', hasPath: false, buttons: 0 },
    ]);
    assert.equal(observed.paneHidden, false);
    assert.equal(observed.diffStatus, 'Workspace diff ready.');
    assert.equal(observed.diffState, 'success');
    assert.equal(observed.diffCloseHidden, false);
    assert.equal(observed.diffTextLength, '+ secret diff body line'.length);
    assert.equal(JSON.stringify(observed).includes('secret diff body'), false, 'no diff content may enter an observation');
  });
});

test('workspace polling times out a stalled body, retains rows, reschedules, and reveals transaction evidence', async () => {
  await withBrowser(async cdp => {
    const fetchSetup = `
      window.__mode = 'stall'; window.__polls = 0;
      window.__events = [{ id: 1, source_boot: 'boot-a', key: 'boot-a:1', at_ms: 1, time: '10:00:00', tool: 'terminal.write', group: 'terminal',
        summary: 'Ran the fixture', status: 'ok', session: 'session-a', txn: null, args: 'command=fixture', outcome: 'exit 0' }];
      const view = () => ({ selected_session: 'session-a', machine_work: false, missing_session: false,
        sessions: [], events: window.__events, counts: { calls: window.__events.length, failures: 0, refusals: 0 },
        truncated: false, audit_unreadable: false });
      window.fetch = async (input, init = {}) => {
        const url = new URL(typeof input === 'string' ? input : input.url, 'http://127.0.0.1');
        if (url.pathname !== '/api/panel/workspace') return new Response('{}', { status: 200 });
        window.__polls += 1;
        if (window.__mode === 'stall') {
          const body = new ReadableStream({ start(controller) {
            window.__stalledBody = controller;
            const abort = () => controller.error(new DOMException('controlled body timeout', 'AbortError'));
            if (init.signal?.aborted) abort(); else init.signal?.addEventListener('abort', abort, { once: true });
          } });
          window.__stalled = true;
          return new Response(body, { status: 200, headers: { 'content-type': 'application/json' } });
        }
        return new Response(JSON.stringify(view()), { status: 200, headers: { 'content-type': 'application/json' } });
      };`;
    await startWorkspace(cdp, { fetchSetup });
    assert.deepEqual(await cdp.evaluate('window.__workspaceErrors'), [], 'workspace script has no runtime errors');
    assert.equal(await cdp.evaluate('window.__polls > 0'), true, 'workspace poll started');
    await cdp.until('window.__stalled === true', 'workspace body did not stall');
    // The panel labels a timed-out poll with its bounded retry count ("… · retry 1/3") and stops
    // after three failures, so one exact string is not a stable expectation. The observation
    // deadline stays generous: the page's own 5 s abort can be scheduled late on a loaded runner.
    await cdp.until("(document.querySelector('#workspace-status')?.textContent || '').startsWith('Live updates disconnected')", 'stalled workspace body did not time out', 15000);
    assert.match(await cdp.evaluate("document.querySelector('#workspace-status')?.textContent || ''"), /^Live updates disconnected · retry \d+\/3$/, 'the timeout is labelled with the bounded retry');
    assert.equal(await cdp.evaluate("document.querySelectorAll('#workspace-events [data-event-id]').length"), 1, 'timeout retained the last row');
    const pausedPolls = await cdp.evaluate('window.__polls');
    await cdp.evaluate("window.__mode='live';window.__events[0].txn='txn-a'");
    // A stalled retry already in flight can hold recovery for one more 5 s abort, then the
    // scheduled poll succeeds; wait past that worst case instead of one poll interval.
    await cdp.until("document.querySelector('#workspace-status')?.textContent === 'Live'", 'workspace recovery did not restore Live', 12000);
    assert.ok(await cdp.evaluate('window.__polls') > pausedPolls, 'finally scheduled another poll');
    assert.equal(await cdp.evaluate("[...document.querySelectorAll('[data-event-id=\"1\"] dt')].find(node => node.textContent === 'Transaction').hidden"), false, 'SSR row Transaction dt became visible');
    assert.equal(await cdp.evaluate("document.querySelector('[data-event-id=\"1\"] [data-evidence=\"transaction\"]').hidden"), false, 'SSR row Transaction dd became visible');
    await cdp.evaluate("window.__events.unshift({ id: 2, source_boot: 'boot-a', key: 'boot-a:2', at_ms: 2, time: '10:00:01', tool: 'browser.open', group: 'browser', summary: 'Opened another page', status: 'ok', session: 'session-a', txn: 'txn-b', args: 'url=https://b.test', outcome: 'opened' })");
    await cdp.until("!!document.querySelector('[data-event-id=\"2\"]')", 'client-created transaction row did not arrive');
    assert.equal(await cdp.evaluate("[...document.querySelectorAll('[data-event-id=\"2\"] dt')].find(node => node.textContent === 'Transaction').hidden"), false, 'client row Transaction dt became visible');
    assert.equal(await cdp.evaluate("document.querySelector('[data-event-id=\"2\"] [data-evidence=\"transaction\"]').hidden"), false, 'client row Transaction dd became visible');
  });
});

test('same-id Browser completion relists targets without re-entering the pane', async () => {
  await withBrowser(async cdp => {
    const fetchSetup = `
      window.__completed = false; window.__lists = 0;
      const opening = { id: 42, source_boot: 'boot-a', key: 'boot-a:42', at_ms: 42, time: '10:00:00', tool: 'browser.open', group: 'browser',
        summary: 'Opening the AI page', status: 'running', session: 'session-a', txn: null,
        args: 'url=https://ai.test', outcome: '' };
      const view = () => ({ selected_session: 'session-a', machine_work: false, missing_session: false,
        sessions: [], events: [window.__completed ? { ...opening, status: 'ok', outcome: 'opened', summary: 'Opened the AI page' } : opening],
        counts: { calls: 1, failures: 0, refusals: 0 }, truncated: false, audit_unreadable: false });
      window.fetch = async (input, init = {}) => {
        const url = new URL(typeof input === 'string' ? input : input.url, 'http://127.0.0.1');
        const json = value => new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } });
        if (url.pathname === '/api/panel/workspace') return json(view());
        if (url.pathname === '/api/panel/browser') {
          window.__lists += 1;
          return json({ targets: window.__completed ? [{ id: 'target-ai', title: 'AI', url: 'https://ai.test', type: 'page' }] : [] });
        }
        if (url.pathname === '/api/panel/browser/cast' || url.pathname === '/api/panel/browser/screenshot') {
          const target = url.searchParams.get('target');
          return json({ target, data: 'ZnJhbWU=', bytes: 5, at_ms: Date.now(), stream: url.pathname.endsWith('/cast') });
        }
        return json({});
      };`;
    await startWorkspace(cdp, { browserVisible: true, fetchSetup });
    await cdp.until("document.querySelector('#browser-operation')?.textContent === 'Opening the AI page' && window.__lists >= 1", 'begin-only Browser operation was not shown');
    assert.equal(await cdp.evaluate("document.querySelectorAll('#browser-targets option').length"), 0, 'begin-only operation unexpectedly listed a target');
    const before = await cdp.evaluate('window.__lists');
    await cdp.evaluate('window.__completed=true');
    await cdp.until("document.querySelector('#browser-operation')?.textContent === 'Opened the AI page' && document.querySelector('#browser-address')?.value === 'https://ai.test' && document.querySelector('#browser-frame')?.dataset.target === 'target-ai'", 'same-id completion did not update operation, targets, address and frame');
    assert.equal(await cdp.evaluate("document.querySelector('[data-event-id=\"42\"]')?.dataset.status"), 'ok', 'completion did not update the existing event row');
    assert.ok(await cdp.evaluate(`window.__lists > ${before}`), 'same-id completion did not relist Browser targets');
    assert.equal(await cdp.evaluate("document.querySelector('#browser-pane').hidden"), false, 'target update required pane re-entry');
    assert.deepEqual(await cdp.evaluate('window.__workspaceErrors'), [], 'same-id completion caused a runtime error');
  });
});

test('workspace reconciliation uses boot-scoped event keys and retains event id metadata', async () => {
  await withBrowser(async cdp => {
    const fetchSetup = `
      window.__phase = 0;
      const event = (boot, status) => ({ id: 42, source_boot: boot, key: boot + ':42', at_ms: 42,
        time: '10:00:00', tool: 'terminal.write', group: 'terminal',
        summary: status === 'running' ? 'Ran the fixture' : 'Finished the fixture', status,
        session: 'session-a', txn: null, args: 'command=fixture',
        outcome: status === 'running' ? '' : 'exit 0' });
      const events = () => window.__phase === 0 ? [event('boot-a', 'running')]
        : window.__phase === 1 ? [event('boot-a', 'failed'), event('boot-b', 'running')]
          : [event('boot-b', 'failed')];
      const view = () => ({ selected_session: 'session-a', machine_work: false, missing_session: false,
        sessions: [], events: events(), counts: { calls: events().length, failures: 0, refusals: 0 },
        truncated: false, audit_unreadable: false });
      window.fetch = async (input, init = {}) => {
        const url = new URL(typeof input === 'string' ? input : input.url, 'http://127.0.0.1');
        const json = value => new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } });
        return json(url.pathname === '/api/panel/workspace' ? view() : {});
      };`;
    await startWorkspace(cdp, { fetchSetup });
    await cdp.until("!!document.querySelector('[data-event-id=\"42\"]')", 'keyed workspace row did not arrive');
    assert.deepEqual(await cdp.evaluate(`(() => {
      const row = document.querySelector('[data-event-id="42"]');
      return { id: row.dataset.eventId, key: row.dataset.eventKey, status: row.dataset.status };
    })()`), { id: '42', key: 'boot-a:42', status: 'running' }, 'new rows retain id metadata and carry their v1 key');

    await cdp.evaluate('window.__phase=1');
    await cdp.until("document.querySelectorAll('#workspace-events [data-event-key]').length === 2", 'equal call ids from different boots did not retain two rows');
    assert.deepEqual(await cdp.evaluate(`[...document.querySelectorAll('#workspace-events [data-event-key]')].map(row => ({
      id: row.dataset.eventId, key: row.dataset.eventKey, status: row.dataset.status,
    }))`), [
      { id: '42', key: 'boot-a:42', status: 'failed' },
      { id: '42', key: 'boot-b:42', status: 'running' },
    ]);

    await cdp.evaluate("window.__phase=2;window.__bootBRow=document.querySelector('[data-event-key=\"boot-b:42\"]')");
    await cdp.until("document.querySelectorAll('#workspace-events [data-event-key]').length === 1 && document.querySelector('[data-event-key=\"boot-b:42\"]')?.dataset.status === 'failed'", 'same-key completion did not update the retained row');
    assert.equal(await cdp.evaluate("document.querySelector('[data-event-key=\"boot-b:42\"]') === window.__bootBRow"), true, 'same-key update replaced the row instead of reconciling it');
    assert.equal(await cdp.evaluate("document.querySelector('[data-event-key=\"boot-b:42\"]').dataset.eventId"), '42', 'reconciled row retained data-event-id');
    assert.deepEqual(await cdp.evaluate('window.__workspaceErrors'), [], 'keyed reconciliation caused a runtime error');
  });
});

test('visible Browser follows AI target changes, preserves fallback mode, retires hung casts, and confirms destructive actions', async () => {
  await withBrowser(async cdp => {
    const fetchSetup = `
      window.__state = { events: [{ id: 10, source_boot: 'boot-a', key: 'boot-a:10', at_ms: 10, time: '10:00:00', tool: 'browser.open', group: 'browser',
        summary: 'Opened the AI page', status: 'ok', session: 'session-a', txn: null, args: 'url=https://old.test', outcome: 'opened' }],
        targets: [{ id: 'target-a', title: 'A', url: 'https://old.test', type: 'page' }], failCast: false, holdCast: false };
      window.__posts = []; window.__listSessions = []; window.__castSignals = [];
      const view = () => ({ selected_session: 'session-a', machine_work: false, missing_session: false,
        sessions: [], events: window.__state.events, counts: { calls: window.__state.events.length, failures: 0, refusals: 0 },
        truncated: false, audit_unreadable: false });
      const frame = (target, stream = true) => ({ target, data: 'ZnJhbWU=', bytes: 5, at_ms: Date.now(), stream });
      window.fetch = async (input, init = {}) => {
        const url = new URL(typeof input === 'string' ? input : input.url, 'http://127.0.0.1');
        const json = value => new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } });
        if (url.pathname === '/api/panel/workspace') return json(view());
        if (url.pathname === '/api/panel/browser') {
          window.__listSessions.push(url.searchParams.get('session'));
          if (window.__state.stopped) return new Response(JSON.stringify({ error: 'browser_stopped' }), { status: 409 });
          return json({ targets: window.__state.targets });
        }
        if (url.pathname === '/api/panel/browser/cast') {
          const signal = init.signal || null; window.__castSignals.push(signal);
          if (window.__state.holdCast) {
            const body = new ReadableStream({ start(controller) {
              window.__heldCastSignal = signal;
              window.__heldCastBodyController = controller;
              if (signal?.aborted) controller.error(new DOMException('aborted', 'AbortError'));
              else signal?.addEventListener('abort', () => controller.error(new DOMException('aborted', 'AbortError')), { once: true });
            } });
            window.__heldCast = true;
            return new Response(body, { status: 200 });
          }
          if (window.__state.failCast) return new Response(JSON.stringify({ error: 'cast_unavailable' }), { status: 502 });
          return json(frame(url.searchParams.get('target')));
        }
        if (url.pathname === '/api/panel/browser/screenshot') return json(frame(url.searchParams.get('target'), false));
        if (url.pathname === '/api/panel/browser/cast/stop') { window.__posts.push({ path: url.pathname, body: JSON.parse(init.body || '{}') }); return json({ stopped: true }); }
        if (url.pathname === '/api/panel/browser/close' || url.pathname === '/api/panel/browser/stop') {
          window.__posts.push({ path: url.pathname, body: JSON.parse(init.body || '{}') });
          if (url.pathname.endsWith('/stop')) window.__state.stopped = true;
          return json(url.pathname.endsWith('/close') ? { closed: true } : { stopped: true });
        }
        return json({});
      };`;
    await startWorkspace(cdp, { browserVisible: true, fetchSetup });
    await cdp.until("document.querySelector('#browser-frame')?.dataset.target === 'target-a'", 'initial Browser target did not render');
    await cdp.until("document.querySelector('#browser-operation')?.textContent === 'Opened the AI page'", 'initial AI operation was not shown');
    const listSessions = await cdp.evaluate('window.__listSessions');
    assert.ok(listSessions.length > 0 && listSessions.every(session => session === 'session-a'), 'Browser resources omitted selected Session');
    await cdp.evaluate('window.__state.failCast=true');
    await cdp.until("document.querySelector('#browser-status')?.textContent.includes('Screenshot fallback')", 'cast failure did not label fallback mode');
    assert.equal(await cdp.evaluate("document.querySelector('#browser-operation').textContent"), 'Opened the AI page', 'fallback text replaced the AI operation');
    await cdp.evaluate("window.__state.events[0]={ id: 11, source_boot: 'boot-a', key: 'boot-a:11', at_ms: 11, time: '10:00:01', tool: 'browser.navigate', group: 'browser', summary: 'Navigated the AI page', status: 'ok', session: 'session-a', txn: null, args: 'url=https://new.test', outcome: 'loaded' };window.__state.targets[0].url='https://new.test'");
    await cdp.until("document.querySelector('#browser-operation')?.textContent === 'Navigated the AI page' && document.querySelector('#browser-address')?.value === 'https://new.test'", 'visible Browser did not follow AI navigation');
    assert.ok((await cdp.evaluate("document.querySelector('#browser-status').textContent")).includes('Screenshot fallback'), 'same-target relist lost fallback mode');
    await cdp.evaluate("window.__state.events.unshift({ id: 12, source_boot: 'boot-a', key: 'boot-a:12', at_ms: 12, time: '10:00:02', tool: 'browser.close', group: 'browser', summary: 'Closed the AI tab', status: 'ok', session: 'session-a', txn: null, args: 'target=target-a', outcome: 'closed' });window.__state.targets=[]");
    await cdp.until("document.querySelectorAll('#browser-targets option').length === 0 && !document.querySelector('#browser-frame')?.dataset.target", 'removed AI target was not cleared');
    await cdp.evaluate("window.__state.failCast=false;window.__state.events.unshift({ id: 13, source_boot: 'boot-a', key: 'boot-a:13', at_ms: 13, time: '10:00:03', tool: 'browser.open', group: 'browser', summary: 'Opened a replacement tab', status: 'ok', session: 'session-a', txn: null, args: 'url=https://old.test', outcome: 'opened' });window.__state.targets=[{ id: 'target-a', title: 'A', url: 'https://old.test', type: 'page' }]");
    await cdp.until("document.querySelector('#browser-frame')?.dataset.target === 'target-a'", 'replacement target did not render');
    await cdp.evaluate('window.__state.holdCast=true');
    await cdp.until('window.__heldCast === true', 'old cast was not held');
    await actions.click(cdp, '#terminal-tab');
    await cdp.evaluate(`(() => {
      if (!window.__heldCastSignal?.aborted) {
        window.__heldCastBodyController.enqueue(new TextEncoder().encode(JSON.stringify({ target: 'target-a', data: 'ZnJhbWU=', bytes: 5, at_ms: Date.now(), stream: true })));
        window.__heldCastBodyController.close();
      }
    })()`);
    await new Promise(resolve => setTimeout(resolve, 150));
    assert.equal(await cdp.evaluate("document.querySelector('#browser-pane').hidden"), true, 'retired cast response reopened the hidden pane');
    assert.deepEqual(await cdp.evaluate('window.__workspaceErrors'), [], 'retired cast response became an unhandled error');
    await cdp.evaluate('window.__state.holdCast=false');
    await actions.click(cdp, '#browser-tab');
    await cdp.until("document.querySelector('#browser-frame')?.dataset.target === 'target-a'", 'Browser did not resume after retiring the old cast');

    await cdp.evaluate('window.__confirmAnswer=false');
    await cdp.evaluate("document.querySelector('#browser-close').click()");
    assert.ok((await cdp.evaluate('window.__confirmMessages')).some(message => /close.*browser tab/i.test(message)), 'Close tab did not confirm');
    assert.equal(await cdp.evaluate("window.__posts.some(post => post.path === '/api/panel/browser/close')"), false, 'cancelled Close tab sent an action');
    await cdp.evaluate('window.__confirmAnswer=true');
    await cdp.evaluate("document.querySelector('#browser-close').click()");
    await cdp.until("window.__posts.some(post => post.path === '/api/panel/browser/close')", 'confirmed Close tab was not sent');
    assert.equal(await cdp.evaluate("window.__posts.find(post => post.path === '/api/panel/browser/close').body.session"), 'session-a');

    await cdp.evaluate('window.__confirmAnswer=false');
    await cdp.evaluate("document.querySelector('#browser-stop').click()");
    assert.ok((await cdp.evaluate('window.__confirmMessages')).some(message => /stop.*browser/i.test(message)), 'Stop browser did not confirm');
    assert.equal(await cdp.evaluate("window.__posts.some(post => post.path === '/api/panel/browser/stop')"), false, 'cancelled Stop browser sent an action');
    await cdp.evaluate('window.__confirmAnswer=true');
    await cdp.evaluate("document.querySelector('#browser-stop').click()");
    await cdp.until("window.__posts.some(post => post.path === '/api/panel/browser/stop')", 'confirmed Stop browser was not sent');
    assert.equal(await cdp.evaluate("window.__posts.find(post => post.path === '/api/panel/browser/stop').body.session"), 'session-a');
    await cdp.until("document.querySelector('#browser-status')?.textContent.includes('Browser stopped')", 'confirmed Stop did not retain its status');
    await cdp.evaluate("window.__state.events.unshift({ id: 14, source_boot: 'boot-a', key: 'boot-a:14', at_ms: 14, time: '10:00:04', tool: 'browser.shutdown', group: 'browser', summary: 'Stopped the browser', status: 'ok', session: 'session-a', txn: null, args: '', outcome: 'stopped' })");
    await cdp.until("document.querySelector('#browser-operation')?.textContent === 'Stopped the browser'", 'shutdown event did not update the AI operation');
    await new Promise(resolve => setTimeout(resolve, 300));
    assert.ok((await cdp.evaluate("document.querySelector('#browser-status').textContent")).includes('Browser stopped'), 'expected stopped read overwrote the explicit Stop status');
  });
});

test('End work session cancellation and non-JSON action errors retain the current page', async () => {
  await withBrowser(async cdp => {
    const fetchSetup = `
      window.__posts = []; window.__polls = 0; window.__ended = false; window.__nonJson = false;
      window.fetch = async (input, init = {}) => {
        const url = new URL(typeof input === 'string' ? input : input.url, 'http://127.0.0.1');
        const json = value => new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } });
        if (url.pathname === '/api/panel/workspace') {
          window.__polls += 1;
          return json({ selected_session: 'session-a', machine_work: false, missing_session: false, sessions: [],
            events: window.__ended ? [{ id: 99, source_boot: 'boot-a', key: 'boot-a:99', at_ms: 99, time: '10:00:09', tool: 'txn.commit', group: 'other', summary: 'txn.commit', status: 'ok', session: null, txn: 'txn-a', args: '', outcome: 'committed' }] : [{ id: 1, source_boot: 'boot-a', key: 'boot-a:1', at_ms: 1, time: '10:00:00', tool: 'terminal.write', group: 'terminal', summary: 'Ran the fixture', status: 'ok', session: 'session-a', txn: null, args: 'command=fixture', outcome: 'exit 0' }],
            counts: { calls: 1, failures: 0, refusals: 0 }, truncated: false, audit_unreadable: false });
        }
        if (url.pathname === '/api/panel/browser') return json({ targets: [] });
        if (url.pathname === '/api/panel/session/session-a/end') {
          window.__posts.push({ path: url.pathname, body: JSON.parse(init.body || '{}') }); window.__ended = true;
          return json({ txn: 'txn-a', state: 'committed' });
        }
        if (url.pathname === '/api/panel/browser/open' && window.__nonJson) return new Response('', { status: 503 });
        return json({});
      };`;
    await startWorkspace(cdp, { browserVisible: true, endDisabled: false, fetchSetup });
    const endState = await cdp.evaluate("({ disabled: document.querySelector('#session-end').disabled, session: document.querySelector('#session-end').dataset.session, errors: window.__workspaceErrors })");
    assert.deepEqual(endState, { disabled: false, session: 'session-a', errors: [] }, 'End control is ready');
    await cdp.evaluate('window.__confirmAnswer=false');
    await cdp.evaluate("document.querySelector('#session-end').click()");
    assert.ok((await cdp.evaluate('window.__confirmMessages')).some(message => /end.*work session/i.test(message)), 'End work session did not confirm');
    assert.equal(await cdp.evaluate("window.__posts.some(post => post.path === '/api/panel/session/session-a/end')"), false, 'cancelled End work session sent a commit');
    assert.equal(await cdp.evaluate("document.querySelector('#session-end').disabled"), false, 'cancelled End work session disabled its control');
    await cdp.evaluate("window.__nonJson=true;document.querySelector('#browser-address').value='https://example.test'");
    await cdp.evaluate("document.querySelector('#browser-open').click()");
    await cdp.until("document.querySelector('#browser-status')?.textContent.includes('HTTP 503')", 'non-JSON error lost its HTTP status');
  });
});

test('successful End work session reloads committed SSR state while cancel and failure stay unchanged', async () => {
  let ended = false;
  let failEnd = false;
  let endPosts = 0;
  let pageLoads = 0;
  const server = createServer((request, response) => {
    const url = new URL(request.url, 'http://127.0.0.1');
    const json = value => {
      response.setHeader('content-type', 'application/json');
      response.end(JSON.stringify(value));
    };
    if (url.pathname === '/panel' && request.method === 'GET') {
      pageLoads += 1;
      response.setHeader('content-type', 'text/html');
      response.end(`<!doctype html><title>End session fixture</title>
        <meta name="summrise-panel" content="test-panel-auth">
        <select id="session-select"><option value="machine">Machine work</option><option value="session-a" selected>session-a</option></select>
        <section id="fixture-session-summary">${ended ? 'Committed' : 'Working'} · fixture author</section>
        ${ended ? '' : '<p id="fixture-open-txn">Open transaction <span class="mono">txn-a</span> — fixture purpose</p>'}
        <section id="workspace-events"><p class="workspace-counts"><span>1 call</span><span>0 failures</span><span>0 refused</span></p><ol class="workspace-event-list"></ol></section>
        <span id="workspace-status" class="chip ok">Live</span>
        <button id="follow-current" aria-pressed="false">Follow off</button>
        <div id="live-tabs"><button id="terminal-tab" data-view="terminal" aria-selected="true">Terminal</button><button id="browser-tab" data-view="browser" aria-selected="false">Browser</button></div>
        <section id="terminal-pane"></section>
        <section id="browser-pane" hidden>
          <select id="browser-targets"></select><input id="browser-address" value="https://old.test">
          <button id="browser-open">Open new tab</button><button id="browser-navigate">Navigate</button>
          <button id="browser-close">Close tab</button><button id="browser-stop">Stop browser</button>
          <p id="browser-operation">Browser idle</p><img id="browser-frame" hidden alt="frame">
          <p id="browser-placeholder">Choose a tab</p><p id="browser-status">No browser action yet.</p><p id="browser-frame-time">No frame received.</p>
        </section>
        <button id="session-end" data-session="session-a" ${ended ? 'disabled' : ''}>End work session</button>
        <script>
          window.__confirmMessages = []; window.__confirmAnswer = true;
          window.confirm = message => { window.__confirmMessages.push(message); return window.__confirmAnswer; };
          ${workspaceSource}
        </script>`);
      return;
    }
    if (url.pathname === '/api/panel/workspace') {
      json({ selected_session: 'session-a', machine_work: false, missing_session: false, sessions: [],
        events: ended ? [{ id: 2, source_boot: 'boot-a', key: 'boot-a:2', at_ms: 2, time: '10:00:01', tool: 'txn.commit', group: 'other', summary: 'Committed the work session', status: 'ok', session: null, txn: 'txn-a', args: '', outcome: 'committed' }]
          : [{ id: 1, source_boot: 'boot-a', key: 'boot-a:1', at_ms: 1, time: '10:00:00', tool: 'terminal.write', group: 'terminal', summary: 'Ran the fixture', status: 'ok', session: 'session-a', txn: 'txn-a', args: 'command=fixture', outcome: 'exit 0' }],
        counts: { calls: 1, failures: 0, refusals: 0 }, truncated: false, audit_unreadable: false });
      return;
    }
    if (url.pathname === '/api/panel/browser') { json({ targets: [] }); return; }
    if (url.pathname === '/api/panel/session/session-a/end' && request.method === 'POST') {
      endPosts += 1;
      request.resume();
      if (failEnd) {
        response.statusCode = 409;
        json({ error: 'controlled_end_failure' });
      } else {
        ended = true;
        json({ txn: 'txn-a', state: 'committed' });
      }
      return;
    }
    json({});
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const base = 'http://127.0.0.1:' + server.address().port;
  try {
    await withBrowser(async cdp => {
      await cdp.send('Page.navigate', { url: base + '/panel?session=session-a' });
      await cdp.until("document.readyState === 'complete' && document.querySelector('#fixture-session-summary')?.textContent.includes('Working')", 'working SSR session fixture did not load');
      assert.equal(await cdp.evaluate("document.querySelector('#session-end').disabled"), false, 'working session End control is disabled');
      assert.equal(await cdp.evaluate("document.querySelector('#fixture-open-txn')?.textContent.includes('txn-a')"), true, 'working session open transaction is missing');

      await cdp.evaluate("window.__confirmAnswer=false;document.querySelector('#session-end').click()");
      assert.equal(endPosts, 0, 'cancelled End work session sent a commit');
      assert.equal(await cdp.evaluate("document.querySelector('#session-end').disabled"), false, 'cancelled End work session changed its control');

      failEnd = true;
      await cdp.evaluate("window.__confirmAnswer=true;document.querySelector('#session-end').click()");
      await cdp.until("document.querySelector('#workspace-status')?.textContent.includes('Could not end work session: controlled_end_failure')", 'failed End work session lost its error handling');
      assert.equal(endPosts, 1, 'failed End work session was not posted exactly once');
      assert.equal(await cdp.evaluate("document.querySelector('#session-end').disabled"), false, 'failed End work session left its control disabled');
      assert.equal(await cdp.evaluate("document.querySelector('#fixture-session-summary')?.textContent.includes('Working')"), true, 'failed End work session changed SSR session state');

      failEnd = false;
      const loadsBefore = pageLoads;
      await cdp.evaluate("document.querySelector('#session-end').click()");
      await cdp.until("document.readyState === 'complete' && document.querySelector('#fixture-session-summary')?.textContent.includes('Committed') && document.querySelector('#session-end')?.disabled && !document.querySelector('#fixture-open-txn')", 'successful End work session did not reload committed SSR state');
      assert.equal(endPosts, 2, 'successful End work session was not posted exactly once');
      assert.ok(pageLoads > loadsBefore, 'successful End work session did not reload the current URL');
      assert.equal(await cdp.evaluate("document.querySelector('#fixture-session-summary')?.textContent.includes('Working')"), false, 'reloaded summary still says Working');
      assert.equal(await cdp.evaluate("new URL(location.href).searchParams.get('session')"), 'session-a', 'End success did not retain the selected Session URL');
    });
  } finally {
    server.closeAllConnections();
    await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
  }
});

test('real CDP rejects protocol and evaluation errors privately and captures a native document', async () => {
  await withBrowser(async cdp => {
    await assert.rejects(cdp.send('NotARealDomain.noSuchMethod'), /CDP protocol error/);
    const result = await cdp.send('Page.navigate', { url: 'data:text/html,<title>driver-transport</title><p>infrastructure only</p>' });
    assert.equal(result.errorText, undefined);
    await cdp.until("document.title==='driver-transport' && document.readyState==='complete'", 'data document did not load');
    assert.equal(await cdp.evaluate('6*7'), 42);
    await assert.rejects(cdp.evaluate("(()=>{throw new Error('private-payload-must-not-escape')})()"), /^Error: browser evaluation failed$/);
    const image = await cdp.send('Page.captureScreenshot', { format: 'png' });
    assert.equal(Buffer.from(image.data, 'base64').subarray(1, 4).toString(), 'PNG');
  });
});

test('a native mouse click opens the targeted summary disclosure once', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, '<details id="all"><summary>All activity</summary><p>infrastructure body</p></details>');
    await actions.click(cdp, '#all > summary');
    assert.equal(await cdp.evaluate("document.querySelector('#all').open"), true);
  });
});

test('a nested summary click opens ancestors without pre-toggling its own disclosure', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, '<details id="all"><summary>All activity</summary><details data-run="fixture"><summary>Run</summary><div class="activity-run-body"></div></details></details>');
    await actions.click(cdp, 'details[data-run] > summary');
    assert.deepEqual(await cdp.evaluate("[document.querySelector('#all').open,document.querySelector('[data-run]').open]"), [true, true]);
  });
});

test('the form contract checks a synthetic boot token privately without inventing script nonces', async () => {
  await withBrowser(async cdp => {
    const token = 'a'.repeat(64);
    const html = `<meta name="summrise-panel" content="${token}"><form id="enroll-form" method="post" action="http://127.0.0.1/panel/enroll"><input name="panel_token" value="${token}"><label for="enroll-console">Console</label><input id="enroll-console" name="console_url"><label for="enroll-code">Code</label><input id="enroll-code" name="code"><input name="force"><input name="allow_plaintext"></form><script>void 0</script>`;
    await documentFixture(cdp, html);
    const observed = await cdp.evaluate(`(${actions.inspectEnrollmentContract.toString()})()`);
    assert.equal(observed.tokenMatchesMeta, true);
    assert.equal(observed.fieldsPresent, true);
    assert.equal(observed.inlineScriptCount, 1);
    assert.equal(observed.noncedInlineScriptCount, 0);
    assert.equal(JSON.stringify(observed).includes(token), false, 'diagnostics cannot contain the token');
    await cdp.evaluate("document.querySelector('[name=panel_token]').value='wrong'");
    assert.equal((await cdp.evaluate(`(${actions.inspectEnrollmentContract.toString()})()`)).tokenMatchesMeta, false);
  });
});

test('a failed interaction resets native media, scale, viewport, focus and request handlers', async () => {
  await withBrowser(async cdp => {
    const network = { handler: null, responseHandler: null, responseObservers: new Set() };
    await documentFixture(cdp, '<input id="focus">');
    const row = await actions.executeInteraction(cdp, network, async () => {
      network.handler = () => true;
      network.responseHandler = () => true;
      network.responseObservers.add(() => {});
      await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'forced-colors', value: 'active' }, { name: 'prefers-reduced-motion', value: 'reduce' }] });
      await cdp.send('Emulation.setDeviceMetricsOverride', { width: 390, height: 900, deviceScaleFactor: 1, mobile: false });
      await cdp.send('Emulation.setPageScaleFactor', { pageScaleFactor: 2 });
      await cdp.evaluate("document.querySelector('#focus').focus()");
      throw new Error('controlled infrastructure assertion');
    });
    assert.equal(row.status, 'fail');
    assert.equal(row.detail, 'controlled infrastructure assertion');
    assert.notEqual(row.cleanupFailed, true, 'the controlled assertion must not mask cleanup failure');
    assert.equal(network.handler, null);
    assert.equal(network.responseHandler, null);
    assert.equal(network.responseObservers.size, 0);
    assert.deepEqual(await cdp.evaluate("[innerWidth,visualViewport.scale,matchMedia('(forced-colors: active)').matches,matchMedia('(prefers-reduced-motion: reduce)').matches,document.activeElement.tagName]"), [1280, 1, false, false, 'BODY']);
  });
});

for (const hiddenFirst of [false, true]) {
  test('native keyboard disclosure follows the Tab-focused summary ' + (hiddenFirst ? 'past a hidden earlier summary' : 'after skip-link focus'), async () => {
    await withBrowser(async cdp => {
      const earlier = hiddenFirst
        ? '<details hidden id="earlier"><summary>Earlier hidden</summary></details>'
        : '<details id="earlier"><summary>Earlier outside main</summary></details>';
      await documentFixture(cdp, '<a class="device-skip" href="#main">Skip</a>' + earlier + '<main id="main" tabindex="-1"><details id="target"><summary>Actual keyboard target</summary><p>Body</p></details></main>');
      await actions.keyboardStart(cdp);
      await actions.key(cdp, 'Tab', 'Tab', 9);
      assert.equal(await cdp.evaluate("document.activeElement.matches('a.device-skip')"), true);
      await actions.key(cdp, 'Enter', 'Enter', 13);
      assert.equal(await cdp.evaluate('location.hash'), '#main');
      await cdp.evaluate("window.enterEvents=[];document.addEventListener('keypress',event=>{if(event.key==='Enter')enterEvents.push({trusted:event.isTrusted})})");
      await exerciseDisclosure(cdp, actions.tabTo, actions.key, actions.requireThat);
      assert.deepEqual(await cdp.evaluate("[document.querySelector('#earlier').open,document.querySelector('#target').open,document.activeElement===document.querySelector('#target > summary')]"), [false, true, true]);
      assert.deepEqual(await cdp.evaluate('enterEvents'), [{ trusted: true }], 'Enter produces exactly one trusted native keypress');
    });
  });
}

test('native Enter honors keydown preventDefault without a synthetic char fallback', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, '<details><summary>Blocked summary</summary><p>body</p></details>');
    await cdp.evaluate("window.keypresses=0;document.querySelector('summary').addEventListener('keydown',event=>event.preventDefault());document.addEventListener('keypress',()=>keypresses++)");
    await actions.keyboardStart(cdp);
    await actions.tabTo(cdp, 'summary');
    await actions.key(cdp, 'Enter', 'Enter', 13);
    assert.deepEqual(await cdp.evaluate("[document.querySelector('details').open,keypresses]"), [false, 0]);
  });
});

test('the actual embedded xterm receives exactly one carriage return from native Enter', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, '<div id="terminal" style="width:800px;height:400px"></div>');
    await cdp.evaluate(readFileSync(new URL('../device/device/assets/xterm.js', import.meta.url), 'utf8'));
    await cdp.evaluate("window.term=new Terminal({cols:80,rows:24});term.open(document.querySelector('#terminal'));window.input=[];term.onData(data=>input.push(data));term.focus()");
    await actions.key(cdp, 'Enter', 'Enter', 13);
    assert.deepEqual(await cdp.evaluate('input'), ['\r']);
  });
});

test('focus moving before keyboard capture fails closed without toggling a different parent', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, '<details><summary>Summary</summary><p>body</p></details><button>Other focus</button>');
    await actions.keyboardStart(cdp);
    const moveFocus = async (transport, selector) => {
      await actions.tabTo(transport, selector);
      await transport.evaluate("document.querySelector('button').focus()");
    };
    await assert.rejects(exerciseDisclosure(cdp, moveFocus, actions.key, actions.requireThat), /focus changed before activation/);
    assert.equal(await cdp.evaluate("document.querySelector('details').open"), false);
  });
});

for (const stage of ['request', 'response']) {
  test(`native Fetch ${stage} release acknowledgement and concurrent reset have one owner`, async () => {
    await withNetworkFixture(async (cdp, network) => {
      let signalPause;
      const paused = new Promise(resolve => { signalPause = resolve; });
      const hold = async event => {
        if (new URL(event.request.url).pathname !== '/api/terminal/owned/read') return false;
        signalPause(event);
        return true;
      };
      if (stage === 'request') network.handler = hold;
      else network.responseHandler = hold;
      await cdp.evaluate("window.completed=false;void fetch('/api/terminal/owned/read').then(response=>response.json()).then(()=>completed=true)");
      const held = await withDeadline(paused, 'native Fetch pause was not observed');
      const release = cdp.send(stage === 'request' ? 'Fetch.continueRequest' : 'Fetch.continueResponse', { requestId: held.requestId });
      await actions.resetInteraction(cdp, network);
      await release;
      await cdp.until('window.completed===true', 'owned Fetch request did not complete');
      assert.equal(cdp.eventFailure, undefined, 'cleanup cannot hide infrastructure event failure');
    });
  });
}

test('an in-flight native Fetch handler drains before reset releases its pause', async () => {
  await withNetworkFixture(async (cdp, network) => {
    let signalEntered;
    let resume;
    const entered = new Promise(resolve => { signalEntered = resolve; });
    const gate = new Promise(resolve => { resume = resolve; });
    network.handler = async event => {
      if (new URL(event.request.url).pathname !== '/held-handler') return false;
      signalEntered();
      await gate;
      return false;
    };
    await cdp.evaluate("window.completed=false;void fetch('/held-handler').then(response=>response.json()).then(()=>completed=true)");
    await withDeadline(entered, 'native Fetch handler did not start');
    const reset = actions.resetInteraction(cdp, network);
    resume();
    await reset;
    await cdp.until('completed===true', 'handler request did not complete');
    assert.equal(cdp.eventFailure, undefined);
    assert.equal(cdp.commandFailures.length, 0);
  });
});

test('navigation cancelling a held native Fetch response leaves no orphan cleanup owner', async () => {
  await withNetworkFixture(async (cdp, network, base) => {
    let signalPause;
    const paused = new Promise(resolve => { signalPause = resolve; });
    network.responseHandler = async event => {
      if (new URL(event.request.url).pathname !== '/api/terminal/cancel/read') return false;
      signalPause(event);
      return true;
    };
    await cdp.evaluate("void fetch('/api/terminal/cancel/read').catch(()=>{})");
    await withDeadline(paused, 'native Fetch response was not paused');
    await cdp.send('Page.navigate', { url: base + '/?after-cancel' });
    await cdp.until("document.readyState==='complete' && location.search==='?after-cancel'", 'cancellation navigation did not finish');
    await actions.resetInteraction(cdp, network);
    assert.equal(cdp.eventFailure, undefined);
    assert.equal(cdp.commandFailures.length, 0);
  });
});

test('a response observer waiting during a browser abort cannot continue a retired interception', async () => {
  await withNetworkFixture(async (cdp, network) => {
    let signalEntered;
    let resume;
    const entered = new Promise(resolve => { signalEntered = resolve; });
    const gate = new Promise(resolve => { resume = resolve; });
    network.responseObservers.add(async event => {
      if (new URL(event.request.url).pathname !== '/api/terminal/abort/read') return;
      signalEntered();
      await gate;
    });
    await cdp.evaluate("window.aborted=false;window.abortController=new AbortController();void fetch('/api/terminal/abort/read',{signal:abortController.signal}).catch(()=>aborted=true)");
    await withDeadline(entered, 'native response observer did not start');
    await cdp.evaluate('abortController.abort()');
    await cdp.until('aborted===true', 'the real browser abort did not complete');
    resume();
    await cdp.drainFetch();
    assert.equal(cdp.eventFailure, undefined, 'a canceled response cannot produce another protocol continuation');
    assert.equal(cdp.commandFailures.length, 0);
  });
});

test('a visual Activity cursor await cannot fulfill a browser-canceled request lease', async () => {
  await withNetworkFixture(async (cdp, network) => {
    network.visualFixture = true;
    let signalEntered;
    let resume;
    const entered = new Promise(resolve => { signalEntered = resolve; });
    const gate = new Promise(resolve => { resume = resolve; });
    const evaluate = cdp.evaluate.bind(cdp);
    // Hold only the production cursor-evaluation boundary, then execute its real
    // expression unchanged. Cancellation comes from the actual browser request.
    cdp.evaluate = async expression => {
      if (expression.startsWith("Number(document.querySelector('#feed')")) {
        signalEntered();
        await gate;
      }
      return evaluate(expression);
    };
    try {
      await cdp.evaluate("window.aborted=false;window.abortController=new AbortController();void fetch('/api/activity',{signal:abortController.signal}).catch(()=>aborted=true)");
      await withDeadline(entered, 'the native visual cursor evaluation did not start');
      await cdp.evaluate('abortController.abort()');
      await cdp.until('aborted===true', 'the real Activity request abort did not complete');
      resume();
      await cdp.drainFetch();
      assert.equal(cdp.eventFailure, undefined, 'a cursor await cannot fulfill a canceled native interception');
      assert.equal(cdp.commandFailures.length, 0);
    } finally {
      resume();
      cdp.evaluate = evaluate;
    }
  });
});

test('a genuine invalid native Fetch release keeps cleanup failed with bounded diagnostics', async () => {
  await withNetworkFixture(async (cdp, network, base) => {
    const invalidId = 'intentionally-invalid-owned-test-request';
    cdp.paused.set(invalidId, false);
    const row = await actions.executeInteraction(cdp, network, async () => {});
    assert.equal(row.status, 'fail');
    assert.equal(row.cleanupFailed, true);
    assert.ok(row.cleanupFailures?.some(item => item.step === 'release-request' && item.error?.kind === 'protocol'), 'genuine native release failure must retain its classification');
    assert.ok(cdp.commandFailures.some(error => error.kind === 'protocol' && error.code === -32602), 'genuine release failure must remain in the global infrastructure failure channel');
    const diagnostic = JSON.stringify(row.cleanupFailures);
    assert.equal(diagnostic.includes(invalidId), false, 'bounded diagnostics cannot expose request IDs');
    assert.equal(diagnostic.includes(base), false, 'bounded diagnostics cannot expose URLs');
  });
});

test('a failed polite close still exits owned Chrome and removes its profile while staying fatal', async () => {
  // Expose only this invocation's owned handles in memory. The production shutdown
  // body is unchanged; only Browser.close rejects with the controlled error below.
  const exposed = await importExposedOpenBrowser();
  const owned = await exposed.openBrowser();
  const send = owned.cdp.send.bind(owned.cdp);
  const failure = Object.assign(new Error('controlled polite close rejection'), {
    kind: 'protocol', method: 'Browser.close', protocolCode: -32000,
  });
  owned.cdp.send = (method, params) => method === 'Browser.close' ? Promise.reject(failure) : send(method, params);
  try {
    await assert.rejects(owned.stop(), error => error === failure, 'the original polite-close error stays fatal');
    assert.ok(owned.browser.exitCode !== null || owned.browser.signalCode !== null, 'the exact owned browser must have exited');
    assert.equal(existsSync(owned.profile), false, 'the verified owned profile must have been removed');
  } finally {
    owned.cdp.send = send;
    if (owned.browser.exitCode === null && owned.browser.signalCode === null) await owned.stop();
  }
});

test('owned browser control acknowledges close while its page connection disappears', async () => {
  const exposed = await importExposedOpenBrowser();
  const owned = await exposed.openBrowser();
  const send = owned.cdp.send.bind(owned.cdp);
  let acknowledged = false;
  owned.cdp.send = (method, params) => {
    const command = send(method, params);
    if (method !== 'Browser.close') return command;
    owned.cdp.socket.close();
    return command.then(answer => { acknowledged = true; return answer; });
  };
  try {
    await owned.stop();
    assert.equal(acknowledged, true, 'the exact owned browser control channel must acknowledge its real close command');
    assert.equal(owned.browser.exitCode, 0, 'the exact owned Chrome must exit normally');
    assert.equal(owned.browser.signalCode, null, 'a fallback signal is not a natural close');
    assert.equal(existsSync(owned.profile), false, 'the verified owned profile must be gone');
  } finally {
    owned.cdp.send = send;
    if (owned.browser.exitCode === null && owned.browser.signalCode === null) await owned.stop();
  }
});

test('an ordinary page disconnect while owned Chrome lives stays fatal after fallback cleanup', async () => {
  const exposed = await importExposedOpenBrowser();
  const owned = await exposed.openBrowser();
  owned.cdp.socket.close();
  await new Promise(resolve => owned.cdp.socket.addEventListener('close', resolve, { once: true }));
  await assert.rejects(owned.stop(), /CDP connection closed/);
  assert.ok(owned.browser.exitCode !== null || owned.browser.signalCode !== null, 'fallback must exit the exact owned Chrome');
  assert.equal(existsSync(owned.profile), false, 'fatal disconnect still removes the verified owned profile');
});

test('a close acknowledgement cannot hide the exact owned launcher exiting by signal', async () => {
  const exposed = await importExposedOpenBrowser();
  const owned = await exposed.openBrowser();
  const send = owned.cdp.send.bind(owned.cdp);
  // Negative CDP boundary: supply a false close ACK while actually terminating only
  // this invocation's owned launcher. The positive case requires the real control ACK.
  owned.cdp.send = (method, params) => {
    if (method !== 'Browser.close') return send(method, params);
    owned.browser.kill('SIGKILL');
    return Promise.resolve({});
  };
  try {
    await assert.rejects(owned.stop(), /owned Chromium did not exit normally/);
    assert.equal(owned.browser.signalCode, 'SIGKILL');
    assert.equal(existsSync(owned.profile), false, 'fatal abnormal exit still removes the verified owned profile');
  } finally {
    owned.cdp.send = send;
    if (owned.browser.exitCode === null && owned.browser.signalCode === null) await owned.stop();
  }
});

test('signal fallback after a false close acknowledgement always stays fatal', async () => {
  const exposed = await importExposedOpenBrowser();
  const owned = await exposed.openBrowser();
  const send = owned.cdp.send.bind(owned.cdp);
  owned.cdp.send = (method, params) => method === 'Browser.close' ? Promise.resolve({}) : send(method, params);
  try {
    let stopRejection;
    await assert.rejects(owned.stop().catch(error => { stopRejection = error; throw error; }), /signal fallback/);
    const profilePresent = existsSync(owned.profile);
    // Build bounded rejection metadata only after preserving the original observation.
    const diagnostic = profilePresent ? {
      kind: stopRejection?.kind || 'command', method: stopRejection?.method || null,
      protocolCode: Number.isInteger(stopRejection?.protocolCode) ? stopRejection.protocolCode : null,
      cleanupFailures: Array.isArray(stopRejection?.cleanupFailures)
        ? stopRejection.cleanupFailures.slice(0, 4).map(item => ({ step: item.step,
          kind: item.error?.kind || 'command', method: item.error?.method || null,
          code: Number.isInteger(item.error?.code) ? item.error.code : null,
          classification: item.error?.classification || null, reason: item.error?.reason || null })) : [],
      ownedExitCode: owned.browser.exitCode, ownedSignal: owned.browser.signalCode,
    } : null;
    assert.equal(profilePresent, false, 'fallback failure still removes the verified owned profile'
      + (diagnostic ? ': ' + JSON.stringify(diagnostic) : ''));
  } finally {
    owned.cdp.send = send;
    if (owned.browser.exitCode === null && owned.browser.signalCode === null) await owned.stop();
  }
});

test('already exited owned Chrome cannot bypass this stop acknowledgement', async () => {
  const exposed = await importExposedOpenBrowser();
  const owned = await exposed.openBrowser();
  const exited = new Promise(resolve => owned.browser.once('exit', resolve));
  await owned.cdp.browserControl.send('Browser.close');
  await withDeadline(exited, 'the exact owned browser did not exit after the external close');
  await assert.rejects(owned.stop(), /close acknowledgement/);
  assert.equal(existsSync(owned.profile), false, 'missing this-stop acknowledgement still removes the verified owned profile');
});

test('acknowledged navigation retirement releases the old body before blank commit and intercepted boot', async t => {
  await withNetworkFixture(async (cdp, network, base) => {
    let signalPause;
    const paused = new Promise(resolve => { signalPause = resolve; });
    network.responseHandler = async event => {
      if (!new URL(event.request.url).pathname.endsWith('/old/read')) return false;
      await cdp.send('Fetch.getResponseBody', { requestId: event.requestId });
      signalPause(event);
      return true;
    };
    await cdp.evaluate("window.oldDone=false;void fetch('/api/terminal/old/read').then(response=>response.json()).then(()=>oldDone=true)");
    const held = await withDeadline(paused, 'the old native response was not held');
    network.handler = async event => {
      if (new URL(event.request.url).pathname !== '/api/terminal/boot/read') return false;
      await cdp.send('Fetch.fulfillRequest', {
        requestId: event.requestId,
        responseCode: 200,
        responseHeaders: [{ name: 'content-type', value: 'application/json' }],
        body: Buffer.from(JSON.stringify({ boundary: true })).toString('base64'),
      });
      return true;
    };
    const send = cdp.send.bind(cdp);
    const order = [];
    let released = false;
    cdp.send = async (method, params, origin) => {
      if (method === 'Network.setBlockedURLs' || method === 'Network.emulateNetworkConditions') {
        const label = method === 'Network.setBlockedURLs'
          ? (params.urls.length ? 'url-deny' : 'url-clear')
          : (params.offline ? 'offline' : 'online');
        order.push('send-' + label);
        const answer = await send(method, params, origin);
        order.push('ack-' + label);
        return answer;
      }
      if (method === 'Fetch.disable') {
        order.push('send-disable');
        const answer = await send(method, params, origin);
        order.push('ack-disable');
        await cdp.until('oldDone===true', 'the disable ACK did not release the old HTTP body');
        released = true;
        return answer;
      }
      if (method === 'Fetch.enable') {
        assert.deepEqual(params.patterns, [
          { urlPattern: '*', requestStage: 'Request' },
          { urlPattern: base + '/api/terminal/*/read*', requestStage: 'Response' },
          { urlPattern: base + '/api/terminal/create', requestStage: 'Response' },
        ], 'the rearmed Fetch domain must preserve the original interception patterns');
        assert.equal(await cdp.evaluate("location.href==='about:blank'"), true);
        order.push('send-enable');
        const answer = await send(method, params, origin);
        order.push('ack-enable');
        return answer;
      }
      if (method === 'Page.navigate') order.push(params.url === 'about:blank' ? 'send-blank' : 'send-target');
      return send(method, params, origin);
    };
    try {
      await actions.navigate(cdp, base + '/boot');
      await cdp.until('bootSeen===true', 'the target boot request was not intercepted');
      assert.equal(released, true);
      assert.deepEqual(order, [
        'send-url-deny', 'ack-url-deny', 'send-offline', 'ack-offline',
        'send-disable', 'ack-disable', 'send-blank', 'send-enable', 'ack-enable',
        'send-url-clear', 'ack-url-clear', 'send-online', 'ack-online', 'send-target',
      ]);
      assert.equal(await cdp.evaluate('navigator.onLine'), true);
      assert.equal(cdp.paused.has(held.requestId), false);
      assert.equal(network.leases.has(held.requestId), false);
      assert.equal(cdp.eventFailure, undefined);
      assert.equal(cdp.commandFailures.length, 0);
      t.diagnostic(JSON.stringify({ window: 'navigation', order, oldBodyReleased: released, bootIntercepted: true, online: true }));
    } finally {
      cdp.send = send;
      if (cdp.paused.has(held.requestId)) await cdp.send('Fetch.continueResponse', { requestId: held.requestId });
    }
  });
});

test('navigation drains an existing response observer and holds queued pauses before disabling', async () => {
  await withNetworkFixture(async (cdp, network, base) => {
    let signalEntered;
    let resume;
    const entered = new Promise(resolve => { signalEntered = resolve; });
    const gate = new Promise(resolve => { resume = resolve; });
    network.responseObservers.add(async event => {
      if (!new URL(event.request.url).pathname.endsWith('/owned/read')) return;
      signalEntered();
      await gate;
    });
    await cdp.evaluate("void fetch('/api/terminal/owned/read')");
    await withDeadline(entered, 'the native response observer did not start');
    const send = cdp.send.bind(cdp);
    let disabled = false;
    cdp.send = (method, params, origin) => {
      if (method === 'Fetch.disable') disabled = true;
      return send(method, params, origin);
    };
    const navigation = actions.navigate(cdp, base + '/');
    let signalQueued;
    const queued = new Promise(resolve => { signalQueued = resolve; });
    const remove = cdp.on('Fetch.requestPaused', event => {
      if (new URL(event.request.url).pathname.endsWith('/queued/read')) signalQueued(event);
    });
    try {
      await cdp.evaluate("void fetch('/api/terminal/queued/read').catch(()=>null)");
      const held = await withDeadline(queued, 'the queued native request was not paused');
      assert.equal(network.phase, 'quiescing');
      assert.equal(cdp.paused.has(held.requestId), true);
      assert.equal(disabled, false, 'the active observer must finish before disable is sent');
      resume();
      await navigation;
      assert.equal(disabled, true);
      assert.equal(cdp.paused.has(held.requestId), false);
      assert.equal(network.leases.has(held.requestId), false);
      assert.equal(cdp.eventFailure, undefined);
      assert.equal(cdp.commandFailures.length, 0);
    } finally {
      remove();
      resume();
      cdp.send = send;
      // Join any already-failed navigation after preserving the primary assertion.
      await Promise.allSettled([navigation]);
    }
  });
});

test('navigation refuses a local pause without an owned lease', async () => {
  await withNetworkFixture(async (cdp, network, base) => {
    cdp.paused.set('native-unowned-pause', true);
    try {
      await assert.rejects(actions.navigate(cdp, base + '/'), /unowned Fetch pause/);
    } finally {
      cdp.paused.delete('native-unowned-pause');
    }
  });
});

test('a genuine duplicate release stays fatal and sticky across later navigation', async t => {
  await withNetworkFixture(async (cdp, network, base) => {
    let signalPause;
    const paused = new Promise(resolve => { signalPause = resolve; });
    network.responseHandler = async event => { signalPause(event); return true; };
    await cdp.evaluate("void fetch('/api/terminal/duplicate/read')");
    const held = await withDeadline(paused, 'the duplicate-release response was not paused');
    await cdp.send('Fetch.continueResponse', { requestId: held.requestId });
    const failureCount = cdp.commandFailures.length;
    let nativeError;
    await assert.rejects(cdp.send('Fetch.continueResponse', { requestId: held.requestId }), error => {
      nativeError = { kind: error.kind, method: error.method, protocolCode: error.protocolCode,
        classification: error.protocolClass || null, reason: error.protocolReason || null };
      return error.kind === 'protocol' && error.method === 'Fetch.continueResponse'
        && Number.isInteger(error.protocolCode) && error.protocolCode < 0;
    });
    const appended = cdp.commandFailures.slice(failureCount);
    assert.equal(appended.length, 1, 'the rejected duplicate must append its own diagnostic');
    const recorded = appended[0];
    assert.equal(recorded.kind, nativeError.kind);
    assert.equal(recorded.method, nativeError.method);
    assert.equal(recorded.code, nativeError.protocolCode);
    const snapshot = structuredClone(recorded);
    await actions.navigate(cdp, base + '/');
    assert.ok(cdp.commandFailures.includes(recorded), 'navigation must retain the exact recorded failure object');
    assert.deepEqual(recorded, snapshot, 'navigation cannot mutate the recorded failure');
    t.diagnostic(JSON.stringify({ nativeDuplicateError: nativeError,
      recordedFailure: { kind: recorded.kind, method: recorded.method, code: recorded.code,
        classification: recorded.classification || null, reason: recorded.reason || null },
      sameRecordedFailureRetained: true }));
  });
});

for (const failed of ['Fetch.disable', 'Fetch.enable']) {
  test(`navigation ${failed} failure stays fatal before target boot`, async () => {
    await withNetworkFixture(async (cdp, network, base) => {
      const send = cdp.send.bind(cdp);
      const original = new Error('injected boundary command failure');
      cdp.send = (method, params, origin) => method === failed ? Promise.reject(original) : send(method, params, origin);
      try {
        await assert.rejects(actions.navigate(cdp, base + '/boot'), error => error === original);
        assert.notEqual(await cdp.evaluate('location.pathname'), '/boot');
      } finally {
        cdp.send = send;
      }
    });
  });
}

test('blank navigation protocol refusal is fatal before re-enabling or target boot', async () => {
  await withNetworkFixture(async (cdp, network, base) => {
    const send = cdp.send.bind(cdp);
    let enabled = false;
    cdp.send = (method, params, origin) => {
      if (method === 'Fetch.enable') enabled = true;
      return send(method, method === 'Page.navigate' && params.url === 'about:blank' ? { url: 'invalid boundary url' } : params, origin);
    };
    try {
      await assert.rejects(actions.navigate(cdp, base + '/boot'), error => error.kind === 'protocol' && error.method === 'Page.navigate');
      assert.equal(enabled, false);
      assert.notEqual(await cdp.evaluate('location.pathname'), '/boot');
    } finally {
      cdp.send = send;
    }
  });
});

test('a quiesced foreign request is blocked and counted before it can reach the second owned origin', async t => {
  await withSecondOrigin(async (other, hits) => {
    await withNetworkFixture(async (cdp, network, base) => {
      let signalEntered;
      let resume;
      const entered = new Promise(resolve => { signalEntered = resolve; });
      const gate = new Promise(resolve => { resume = resolve; });
      network.responseObservers.add(async event => {
        if (!new URL(event.request.url).pathname.endsWith('/owned/read')) return;
        signalEntered();
        await gate;
      });
      await cdp.evaluate("void fetch('/api/terminal/owned/read')");
      await withDeadline(entered, 'the policy fixture observer did not start');
      const navigation = actions.navigate(cdp, base + '/');
      let signalForeign;
      const foreign = new Promise(resolve => { signalForeign = resolve; });
      const remove = cdp.on('Fetch.requestPaused', event => {
        if (new URL(event.request.url).origin === other) signalForeign(event);
      });
      try {
        await cdp.evaluate(`window.foreignDone=false;void fetch(${JSON.stringify(other + '/queued')}).catch(()=>null).finally(()=>foreignDone=true)`);
        await withDeadline(foreign, 'the quiesced foreign request was not observed');
        assert.equal(network.blocked, 1, 'the quiesced policy violation must remain accounted');
        await cdp.until('foreignDone===true', 'the foreign request was not refused');
        assert.deepEqual(hits(), { httpHits: 0, wsHits: 0 });
        resume();
        await navigation;
        assert.deepEqual(hits(), { httpHits: 0, wsHits: 0 });
        assert.equal(network.blocked, 1);
        assert.equal(cdp.eventFailure, undefined);
        assert.equal(cdp.commandFailures.length, 0);
        t.diagnostic(JSON.stringify({ window: 'quiescing', protocol: 'http', ...hits(), blocked: network.blocked }));
      } finally {
        remove();
        resume();
        await Promise.allSettled([navigation]);
      }
    });
  });
});

for (const websocket of [false, true]) {
  test(`a new foreign ${websocket ? 'WebSocket' : 'HTTP'} request stays blocked while Fetch is disabled`, async t => {
    await withSecondOrigin(async (other, hits) => {
      await withNetworkFixture(async (cdp, network, base) => {
        const send = cdp.send.bind(cdp);
        let probed = false;
        cdp.send = async (method, params, origin) => {
          const answer = await send(method, params, origin);
          if (method === 'Fetch.disable') {
            probed = true;
            await foreignRequest(cdp, other + '/disabled', websocket);
            assert.deepEqual(hits(), { httpHits: 0, wsHits: 0 }, 'disabled-domain policy must prevent second-origin contact');
            t.diagnostic(JSON.stringify({ window: 'fetch-disabled', protocol: websocket ? 'websocket' : 'http', ...hits() }));
          }
          return answer;
        };
        try {
          await actions.navigate(cdp, base + '/');
          assert.equal(probed, true);
          assert.deepEqual(hits(), { httpHits: 0, wsHits: 0 });
          assert.equal(cdp.eventFailure, undefined);
          assert.equal(cdp.commandFailures.length, 0);
        } finally {
          cdp.send = send;
        }
      });
    });
  });
}

for (const failed of ['url-deny', 'offline-deny', 'url-clear', 'online-clear']) {
  test(`a native network guard ${failed} protocol refusal stays fatal before target boot`, async t => {
    await withNetworkFixture(async (cdp, network, base) => {
      const send = cdp.send.bind(cdp);
      let injected = false;
      let observed;
      cdp.send = (method, params, origin) => {
        const match = failed === 'url-deny'
          ? method === 'Network.setBlockedURLs' && params.urls.length
          : failed === 'url-clear'
            ? method === 'Network.setBlockedURLs' && !params.urls.length
            : failed === 'offline-deny'
              ? method === 'Network.emulateNetworkConditions' && params.offline
              : method === 'Network.emulateNetworkConditions' && !params.offline;
        if (match) {
          injected = true;
          return send(method, method === 'Network.setBlockedURLs'
            ? { urls: 'native invalid vector' }
            : { ...params, offline: 'native invalid boolean' }, origin);
        }
        return send(method, params, origin);
      };
      try {
        await assert.rejects(actions.navigate(cdp, base + '/boot'), error => {
          observed = error;
          return error.kind === 'protocol' && error.protocolCode === -32602 && error.method.startsWith('Network.');
        });
        assert.equal(injected, true);
        assert.notEqual(await cdp.evaluate('location.pathname'), '/boot');
        t.diagnostic(JSON.stringify({ fault: failed, kind: observed.kind, code: observed.protocolCode, method: observed.method, targetBooted: false, phase: network.phase }));
      } finally {
        cdp.send = send;
      }
    });
  });
}

const auditFact = (expectation, predicate) => expectation.required.some(predicate) || expectation.forbidden.some(predicate);
const requiresNote = (expectation, name) => expectation.required.some(fact => fact.role === 'status' && fact.name === name);
const forbidsNote = (expectation, name) => expectation.forbidden.some(fact => fact.role === 'status' && fact.name === name);

test('live audit expectations require no note but keep the wrong scope forbidden', () => {
  const live = (preset, selection) => adaptPanelSemanticExpectation(preset, {
    selection, audit: 'live', auditNotes: auditNoteNames,
  });

  const current = live(panelNormalExpectation, 'current');
  for (const name of Object.values(auditNoteNames)) assert.equal(requiresNote(current, name), false, name);
  assert.equal(forbidsNote(current, auditNoteNames.deviceEmpty), true, 'a Session may not claim a device-wide absence');
  assert.equal(forbidsNote(current, auditNoteNames.sessionEmpty), false);
  assert.equal(forbidsNote(current, auditNoteNames.unreadable), false);

  const machine = live(panelNormalExpectation, 'machine');
  assert.equal(forbidsNote(machine, auditNoteNames.sessionEmpty), true, 'Machine work may not claim a Session-wide absence');
  assert.equal(forbidsNote(machine, auditNoteNames.deviceEmpty), false);
  assert.equal(forbidsNote(machine, auditNoteNames.unreadable), false);

  const missing = live(panelMissingSessionExpectation, 'missing');
  assert.equal(forbidsNote(missing, auditNoteNames.deviceEmpty), true);
  assert.equal(forbidsNote(missing, auditNoteNames.sessionEmpty), true);
  assert.equal(forbidsNote(missing, auditNoteNames.unreadable), false);

  // Deterministic mode must not lose the preset's own audit facts.
  const normal = adaptPanelSemanticExpectation(panelNormalExpectation, { selection: 'current' });
  assert.equal(forbidsNote(normal, auditNoteNames.deviceEmpty), true);
  assert.equal(auditFact(normal, fact => fact.role === 'status' && fact.name === auditNoteNames.sessionEmpty), true);
});

test('Files semantic adaptation keeps the enabled tab selected and other live panes forbidden', () => {
  const expectation = adaptPanelSemanticExpectation(semantic.panelFilesExpectation, { selection: 'machine' });
  // On the flat Live view selection belongs to the view's tab fact and enabled state to the
  // Live tablist's tab fact; both remain required, as two facts rather than one merged fact.
  assert.ok(expectation.required.some(fact => fact.role === 'tab' && fact.name === 'Files'
    && fact.selected === true && fact.hidden === false), 'the Files tab is selected and visible');
  assert.ok(expectation.required.some(fact => fact.role === 'tab' && fact.name === 'Files'
    && fact.disabled === false && fact.hidden === false), 'the Files tab is enabled and visible');
  assert.ok(expectation.required.some(fact => fact.role === 'tabpanel' && fact.name === 'Files' && fact.hidden === false));
  assert.ok(expectation.forbidden.some(fact => fact.role === 'tabpanel' && fact.name === 'Terminal'));
  assert.ok(expectation.forbidden.some(fact => fact.role === 'tabpanel' && fact.name === 'Browser'));
});

test('Operations semantic fixture names the fourth tab and its tabpanel without weakening the other views', () => {
  const operations = adaptPanelSemanticExpectation(panelOperationsExpectation, { selection: 'machine' });
  assert.ok(operations.required.some(fact => fact.role === 'tab' && fact.name === 'Operations'
    && fact.selected === true && fact.hidden === false), 'the fourth tab is named and selected');
  assert.ok(operations.required.some(fact => fact.role === 'tab' && fact.name === 'Operations'
    && fact.disabled === false && fact.hidden === false), 'the fourth tab is enabled and visible');
  assert.ok(operations.required.some(fact => fact.role === 'tabpanel' && fact.name === 'Operations' && fact.hidden === false));
  assert.ok(operations.forbidden.some(fact => fact.role === 'tabpanel' && fact.name === 'Files'));

  // Another Live view still names the fourth tab but leaves it unselected. The shared shell preset
  // deliberately owns no Live tab facts, so it must not gain them to satisfy this check.
  const files = adaptPanelSemanticExpectation(semantic.panelFilesExpectation, { selection: 'current' });
  assert.ok(files.required.some(fact => fact.role === 'tab' && fact.name === 'Operations'
    && fact.selected === false && fact.disabled === false && fact.hidden === false), 'other Live views keep the tab unselected');
  const normal = adaptPanelSemanticExpectation(panelNormalExpectation, { selection: 'current' });
  assert.equal(normal.required.some(fact => fact.role === 'tab'), false, 'the shared shell owns no Live tab facts');
});

test('Operations tab polls only while visible and stops when the pane is left', async () => {
  await withBrowser(async cdp => {
    const fetchSetup = `
      window.__opsPolls = 0; window.__opsQueries = [];
      window.fetch = async (input, init = {}) => {
        const url = new URL(typeof input === 'string' ? input : input.url, 'http://127.0.0.1');
        const json = value => new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } });
        if (url.pathname === '/api/panel/ops') {
          window.__opsPolls += 1;
          window.__opsQueries.push(url.search);
          return json({ schema_version: 1, session: 'session-a', machine_work: false, missing_session: false, truncated: false,
            operations: [{ id: 7, at_ms: 7, time: '10:00:07', tool: 'runs.exec', group: 'runs', summary: 'Ran a command',
              status: 'ok', session: 'session-a', txn: 'txn-a', outcome: 'exit 0', key: 'boot-a:7' }] });
        }
        if (url.pathname === '/api/panel/workspace') return json({ schema_version: 1, selected_session: 'session-a',
          machine_work: false, missing_session: false, audit_unreadable: false, sessions: [], events: [],
          counts: { calls: 0, failures: 0, refusals: 0 }, truncated: false });
        return json({});
      };`;
    await startWorkspace(cdp, { fetchSetup });
    assert.deepEqual(await cdp.evaluate('window.__workspaceErrors'), [], 'workspace script has no runtime errors');
    assert.equal(await cdp.evaluate('window.__opsPolls'), 0, 'a hidden Operations tab must not poll');

    await actions.click(cdp, '#ops-tab');
    await cdp.until("document.querySelector('#ops-pane')?.hidden === false", 'Operations pane did not open');
    assert.equal(await cdp.evaluate("document.querySelector('#terminal-pane')?.hidden"), true);
    assert.equal(await cdp.evaluate("document.querySelector('#ops-tab')?.getAttribute('aria-selected')"), 'true');
    await cdp.until("document.querySelectorAll('#ops-list .ops-row').length > 0", 'Operations rows did not arrive');
    const observed = await driver.operationsObservation(cdp);
    assert.equal(observed.paneHidden, false);
    assert.deepEqual(observed.rows.map(row => [row.id, row.tool, row.status, row.label, row.summary]),
      [['7', 'runs.exec', 'ok', 'Done', 'Ran a command']]);
    assert.equal(observed.privacy, true, 'Operations must not render URLs, arguments or tokens');
    assert.ok((await cdp.evaluate('window.__opsQueries'))[0].includes('session=session-a'), 'the ops query carries the selected Session');

    const before = await cdp.evaluate('window.__opsPolls');
    await cdp.until(`window.__opsPolls > ${before}`, 'a visible Operations tab keeps polling', 5000);
    await actions.click(cdp, '#terminal-tab');
    await cdp.until("document.querySelector('#ops-pane')?.hidden === true", 'Operations pane did not close');
    const atLeave = await cdp.evaluate('window.__opsPolls');
    await new Promise(resolve => setTimeout(resolve, 1400));
    assert.equal(await cdp.evaluate('window.__opsPolls'), atLeave, 'leaving the tab stops Operations polling');
    assert.deepEqual(await cdp.evaluate('window.__workspaceErrors'), [], 'no runtime error while switching tabs');
  });
});

test('a stale Operations response after a Session change is never rendered', async () => {
  await withBrowser(async cdp => {
    const fetchSetup = `
      window.__opsGate = null; window.__opsQueries = [];
      const opsView = session => ({ schema_version: 1, session, machine_work: session === 'machine',
        missing_session: false, truncated: false,
        operations: [{ id: session === 'session-a' ? 1 : 2, at_ms: 1, time: '10:00:01', tool: 'state.get',
          group: 'state', summary: 'Read device state', status: 'ok', session, txn: null, outcome: '',
          key: 'boot-a:' + (session === 'session-a' ? 1 : 2) }] });
      const json = value => new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } });
      window.fetch = async (input, init = {}) => {
        const url = new URL(typeof input === 'string' ? input : input.url, 'http://127.0.0.1');
        if (url.pathname === '/api/panel/ops') {
          const session = url.searchParams.get('session') || 'machine';
          window.__opsQueries.push(session);
          if (session === 'session-a' && !window.__opsGate) {
            return new Promise(resolve => { window.__opsGate = resolve; });
          }
          return json(opsView(session));
        }
        if (url.pathname === '/api/panel/workspace') return json({ schema_version: 1, selected_session: 'session-a',
          machine_work: false, missing_session: false, audit_unreadable: false, sessions: [], events: [],
          counts: { calls: 0, failures: 0, refusals: 0 }, truncated: false });
        return json({});
      };`;
    await startWorkspace(cdp, { fetchSetup });
    await actions.click(cdp, '#ops-tab');
    await cdp.until('!!window.__opsGate', 'the first Operations request did not stall');
    await cdp.evaluate(`(() => { const select = document.querySelector('#session-select');
      select.value = 'session-b'; select.dispatchEvent(new Event('change', { bubbles: true })); })()`);
    await cdp.evaluate('window.__opsGate(window.__opsGate.__unused || new Response(JSON.stringify({ schema_version: 1, session: "session-a", machine_work: false, missing_session: false, truncated: false, operations: [{ id: 1, at_ms: 1, time: "10:00:01", tool: "state.get", group: "state", summary: "STALE SESSION ROW", status: "ok", session: "session-a", txn: null, outcome: "", key: "boot-a:1" }] }), { status: 200, headers: { "content-type": "application/json" } }))');
    await cdp.until("document.querySelector('#ops-list')?.textContent.includes('Read device state')", 'the newer Session response did not settle');
    const observed = await driver.operationsObservation(cdp);
    assert.equal(observed.rows.length, 1);
    assert.equal(observed.rows[0].id, '2', 'the stale Session row must not survive a Session change');
    assert.equal(await cdp.evaluate("document.querySelector('#ops-list')?.textContent.includes('STALE')"), false);
    assert.deepEqual(await cdp.evaluate('window.__workspaceErrors'), []);
  });
});

test('Files preview observation reads bounded controls without exposing file content', async () => {
  await withBrowser(async cdp => {
    await documentFixture(cdp, `<!doctype html><title>Files preview observation</title>
      <section id="files-pane" data-path="README.md">
        <ul id="files-list" aria-label="Workspace files">
          <li class="files-row"><span class="files-name">README.md</span><span class="files-kind">File</span>
            <span class="files-length">14 bytes</span><button id="files-preview" data-path="README.md" aria-label="Preview README.md">Preview</button></li>
          <li class="files-row"><button class="files-directory" data-path="docs" aria-label="Open directory docs">docs</button></li>
        </ul>
        <section id="files-preview-pane">
          <p id="files-preview-status" role="status" data-state="success">Workspace preview ready.</p>
          <button id="files-preview-close">Close preview</button>
          <pre id="files-preview-text">secret preview body</pre>
        </section>
      </section>`);
    assert.equal(typeof driver.filesPreviewObservation, 'function', 'a preview observation must exist');
    assert.deepEqual(await driver.filesPreviewObservation(cdp), {
      previewPaths: ['README.md'], directoryPaths: ['docs'], previewHidden: false,
      previewStatus: 'Workspace preview ready.', previewState: 'success',
      previewCloseHidden: false, previewTextLength: 19, focusId: '', paneHidden: false,
    });
  });
});

test('Files preview semantic fixture names its controls but never the file content', () => {
  assert.ok(semantic.panelFilesPreviewExpectation, 'a preview semantic expectation must exist');
  const expectation = adaptPanelSemanticExpectation(semantic.panelFilesPreviewExpectation, { selection: 'machine' });
  const statusFacts = expectation.required.filter(fact => fact.role === 'status'
    && fact.parentRole === 'tabpanel' && fact.parentName === 'Files');
  assert.equal(statusFacts.length, 1);
  assert.equal(statusFacts[0].count, 2, 'the Files pane and the preview pane each carry a status');
  assert.ok(expectation.required.some(fact => fact.role === 'button' && fact.name === 'Close preview' && fact.hidden === false));
  assert.ok(expectation.required.some(fact => fact.role === 'button' && fact.namePrefix === 'Preview ' && fact.hidden === false));
  assert.equal(JSON.stringify(expectation).includes('secret preview body'), false);
});

test('Files preview semantic capture sees named controls but not the <pre> content', async () => {
  const html = `<!doctype html><title>preview semantic</title>
      <section id="files-pane" role="tabpanel" aria-label="Files" data-path="README.md">
        <ul id="files-list" aria-label="Workspace files">
          <li><button id="files-preview" data-path="README.md" aria-label="Preview README.md">Preview</button></li>
        </ul>
        <p id="files-status" role="status" aria-live="polite">1 entry in this directory.</p>
        <section id="files-preview-pane">
          <p id="files-preview-status" role="status" aria-live="polite">Workspace preview ready.</p>
          <button id="files-preview-close" type="button">Close preview</button>
          <pre id="files-preview-text">secret preview body</pre>
        </section>
      </section>`;
  const server = createServer((request, response) => {
    response.setHeader('content-type', 'text/html; charset=utf-8');
    response.end(html);
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const base = 'http://127.0.0.1:' + server.address().port;
  try {
    await withBrowser(async cdp => {
      await cdp.send('Page.navigate', { url: base + '/panel' });
      await cdp.until("document.readyState === 'complete'", 'preview semantic fixture did not load');
      const expectation = { required: [
        { role: 'button', name: 'Preview README.md', hidden: false },
        { role: 'button', name: 'Close preview', hidden: false },
        { role: 'status', name: 'Workspace preview ready.', live: 'polite', hidden: false },
      ], forbidden: [] };
      await driver.assertSettledSemantic({ cdp, helper: semantic, expectation, detail: 'preview semantic acceptance failed' });
      const tree = await cdp.evaluate(`(${semantic.captureDeviceUiSemanticTree.toString()})()`);
      assert.equal(JSON.stringify(tree).includes('secret preview body'), false, 'file content must not enter the semantic tree');
    });
  } finally {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
});

test('the real browser inserts diff line text as textContent, never as HTML', async () => {
  const payload = '<img src=x onerror="window.__diffXss=1">';
  await withBrowser(async cdp => {
    await documentFixture(cdp, `<!doctype html><title>diff text safety</title>
      <meta name="summrise-panel" content="test-panel-auth">
      <select id="session-select"><option value="machine" selected>machine</option></select>
      <section id="workspace-events">
        <div class="workspace-event-summary">
          <button id="file-diff" class="files-diff-button" type="button" data-path="note.md" data-session="work-a">Show what changed</button>
        </div>
      </section>
      <span id="workspace-status"></span>
      <button id="follow-current" aria-pressed="true"></button>
      <div id="live-tabs"><button data-view="files" aria-selected="true">Files</button></div>
      <section id="files-pane">
        <nav id="files-breadcrumbs"></nav><p id="files-status"></p><button id="files-retry" hidden></button>
        <ul id="files-list"></ul>
        <section id="file-diff-pane" hidden>
          <p id="file-diff-status" role="status" aria-live="polite" data-state="loading"></p>
          <button id="file-diff-close" hidden>Close diff</button>
          <pre id="file-diff-text"></pre>
        </section>
      </section>`);
    await cdp.until("!!document.querySelector('#file-diff-text')", 'diff fixture did not parse');
    await cdp.evaluate(`(() => {
      window.__diffRequests = [];
      window.fetch = (path, options = {}) => {
        window.__diffRequests.push({ path: String(path), token: (options.headers || {})['x-summrise-panel'] || '' });
        if (String(path).startsWith('/api/panel/files?')) {
          return Promise.resolve({ ok: true, status: 200, json: async () => ({ root: 'workspace', path: '', truncated: false, entries: [] }) });
        }
        if (String(path).startsWith('/api/panel/files/diff?')) {
          return Promise.resolve({ ok: true, status: 200, json: async () => ({ schema_version: 1, path: 'note.md', session: 'work-a', baseline: 'available', new_file: false, truncated: false, lines: [{ kind: 'added', text: ${JSON.stringify(payload)} }] }) });
        }
        return Promise.resolve({ ok: false, status: 404, json: async () => ({ error: 'not_found' }) });
      };
      ${workspaceSource}
    })()`);
    await cdp.until("document.querySelector('#files-list').dataset.path !== undefined || document.querySelector('#files-status').textContent.length > 0", 'files listing did not settle');
    await cdp.evaluate(`document.querySelector('.files-diff-button').click()`);
    await cdp.until("document.querySelector('#file-diff-status').dataset.state === 'success'", 'diff did not paint');
    const observed = await cdp.evaluate(`(() => {
      const pre = document.querySelector('#file-diff-text');
      return {
        text: pre.textContent,
        children: pre.children.length,
        html: pre.innerHTML,
        xss: window.__diffXss === 1,
        token: (window.__diffRequests.find(r => r.path.includes('/files/diff')) || {}).token || '',
        diffRequests: window.__diffRequests.filter(r => r.path.includes('/files/diff')).length,
        paneHidden: document.querySelector('#file-diff-pane').hidden,
      };
    })()`);
    assert.equal(observed.xss, false, 'injected markup must not execute');
    assert.equal(observed.children, 0, 'no child element means no HTML parsing occurred');
    assert.equal(observed.text, '+ ' + payload);
    assert.equal(observed.html.includes('<img'), false, 'the pre must hold escaped text only');
    assert.equal(observed.token, 'test-panel-auth', 'the boot token header must be sent');
    assert.equal(observed.diffRequests, 1, 'no automatic retry');
    assert.equal(observed.paneHidden, false, 'a successful paint unhides the pane');
  });
});

test('every held diff trigger arms the hold before it fires', () => {
  const start = driverSource.indexOf('async function filesDiffInteractions(');
  assert.ok(start >= 0, 'production diff interaction must be extractable');
  const end = driverSource.indexOf('\n}\n', start);
  assert.ok(end > start, 'production diff interaction must have a bounded body');
  const lines = driverSource.slice(start, end).split('\n');
  const waits = lines.flatMap((line, i) => /^\s*await waitForHeld\(/.test(line) ? [i] : []);
  assert.equal(waits.length, 3, 'all three held diff cases must wait for an in-flight request');
  for (const wait of waits) {
    let trigger = -1;
    for (let i = wait - 1; i >= 0; i--) {
      if (/^\s*await (key\(cdp, 'Enter'|click\(cdp, '#file-diff')/.test(lines[i])) { trigger = i; break; }
    }
    assert.ok(trigger >= 0, `wait ${wait} has no preceding diff trigger`);
    let arm = -1;
    for (let i = trigger - 1; i >= 0; i--) {
      if (/^\s*hold\s*=\s*true\s*;/.test(lines[i])) { arm = i; break; }
    }
    assert.ok(arm >= 0, `diff trigger ${trigger} fires before the hold is armed`);
    for (let i = arm + 1; i <= trigger; i++) {
      assert.ok(!/^\s*hold\s*=\s*false\s*;/.test(lines[i]),
        `the hold is disarmed between arming and trigger ${trigger}`);
    }
  }
});

test('an early auto-fulfilled diff request re-arms the hold and one re-fire yields a held request', async () => {
  const state = { hold: false, held: null, requests: [] };
  const observed = [];
  const requestPaused = () => {
    state.requests.push({ path: 'note.md', session: 'session-a' });
    if (state.hold) { state.held = { requestId: 'held-after-re-fire' }; observed.push('held'); }
    else observed.push('auto-fulfilled');
  };
  // The CDP pause for the trigger lands after the wait takes its baseline but before the hold is
  // armed: the exact race that used to fail on a loaded CI lane.
  const early = setTimeout(requestPaused, 5);
  try {
    await actions.waitForDiffHold(state, requestPaused, { timeoutMs: 1000, pollMs: 5 });
  } finally {
    clearTimeout(early);
  }
  assert.deepEqual(observed, ['auto-fulfilled', 'held']);
  assert.equal(state.hold, true);
  assert.equal(state.requests.length, 2);
  assert.equal(state.held.requestId, 'held-after-re-fire');
});

test('a diff hold wait stays bounded and reports request count, hold and elapsed on failure', async () => {
  const state = { hold: false, held: null, requests: [] };
  let refires = 0;
  const early = setTimeout(() => { state.requests.push('early'); }, 5);
  try {
    await assert.rejects(
      actions.waitForDiffHold(state, async () => { refires++; state.requests.push('re-fire'); },
        { timeoutMs: 200, pollMs: 5 }),
      error => {
        assert.match(error.message, /the diff request was not held in flight/);
        assert.match(error.message, /requests 0->2/);
        assert.match(error.message, /hold=true/);
        assert.match(error.message, /re-fired=true/);
        assert.match(error.message, /elapsed=\d+ms/);
        return true;
      });
  } finally {
    clearTimeout(early);
  }
  assert.equal(refires, 1, 'the retry is bounded to a single re-fire');
});

// --- Bounded infrastructure retry -------------------------------------------------------------
// The gate may spend ONE second attempt on a named browser-startup/navigation signature only.
// These tests are the fail-closed proof: a real assertion failure is never retried or accepted.

test('a CDP exception is reduced to a bounded class signature without copying page text', () => {
  assert.equal(driver.exceptionSignature({ exceptionDetails: { exception: { description: 'TypeError: Failed to fetch\n  at https://private.example/x?token=abc' } } }), 'network-abort');
  assert.equal(driver.exceptionSignature({ exceptionDetails: { text: 'Uncaught (in promise) DOMException: The operation was aborted' } }), 'network-abort');
  assert.equal(driver.exceptionSignature({ exceptionDetails: { exception: { description: 'TypeError: Cannot read properties of undefined at secret-value' } } }), 'other');
  assert.equal(driver.exceptionSignature({}), 'other');
});

test('only named infrastructure signatures earn a retry; real assertion failures do not', () => {
  const navigationAbort = { status: 'fail', cases: [], interactions: [{ name: 'browser-script-errors', status: 'fail', count: 1,
    infrastructure: { events: [], commands: [], exceptions: ['network-abort'] } }] };
  assert.equal(driver.infraRetryReason(navigationAbort), 'single-page-exception');
  const unknownException = structuredClone(navigationAbort);
  unknownException.interactions[0].infrastructure.exceptions = ['other'];
  assert.equal(driver.infraRetryReason(unknownException), 'single-page-exception', 'one uncaught exception with no assertions failing is a bounded infra race');
  const cdpFailure = structuredClone(navigationAbort);
  cdpFailure.interactions[0].infrastructure.commands = [{ kind: 'protocol', method: 'Fetch.continueRequest' }];
  assert.equal(driver.infraRetryReason(cdpFailure), null);
  const multipleExceptions = structuredClone(navigationAbort);
  multipleExceptions.interactions[0].count = 2;
  multipleExceptions.interactions[0].infrastructure.exceptions = ['network-abort', 'network-abort'];
  assert.equal(driver.infraRetryReason(multipleExceptions), null);

  const stoppedBrowser = { status: 'fail', cases: [], interactions: [{ name: 'panel-workspace-browser', status: 'fail',
    detail: 'Open new tab did not list the real target; options=[]; served={"status":409,"targets":null,"error":"browser_stopped","keys":["error","detail"]}' }] };
  assert.equal(driver.infraRetryReason(stoppedBrowser), 'chrome-lifecycle');
  const stoppedAndAssertion = structuredClone(stoppedBrowser);
  stoppedAndAssertion.cases = [{ name: 'panel-normal', status: 'fail', failures: [{ check: 'required-semantic', detail: 'Required semantic fact is missing or duplicated' }] }];
  assert.equal(driver.infraRetryReason(stoppedAndAssertion), null, 'a lifecycle answer plus an assertion failure stays closed');
  const otherBrowserFailure = structuredClone(stoppedBrowser);
  otherBrowserFailure.interactions[0].detail = 'Open new tab did not list the real target; options=[a]; served={"status":200,"targets":[]}';
  assert.equal(driver.infraRetryReason(otherBrowserFailure), null, 'a real browser listing failure is never an infra retry');

  const navTimeout = { status: 'fail', cases: [{ name: 'panel-normal', status: 'fail', failures: [{ check: 'browser', detail: 'new document did not finish loading' }] }], interactions: [] };
  assert.equal(driver.infraRetryReason(navTimeout), 'navigation-timeout');
  const semanticFailure = { status: 'fail', cases: [{ name: 'panel-normal', status: 'fail', failures: [{ check: 'required-semantic', detail: 'Required semantic fact is missing or duplicated' }] }], interactions: [] };
  assert.equal(driver.infraRetryReason(semanticFailure), null);
  const combinedInfra = structuredClone(stoppedBrowser);
  combinedInfra.interactions.push(navigationAbort.interactions[0]);
  assert.equal(driver.infraRetryReason(combinedInfra), 'chrome-lifecycle+single-page-exception', 'two named infra signatures may share one bounded retry');
  const mixed = structuredClone(navTimeout);
  mixed.interactions = [{ name: 'root-panel-and-navigation', status: 'fail', failures: [{ check: 'a11y', detail: 'navigation check failed' }] }];
  assert.equal(driver.infraRetryReason(mixed), null, 'an assertion failure plus an infra error must stay closed');
  assert.equal(driver.infraRetryReason({ status: 'pass', cases: [], interactions: [] }), null);
  assert.equal(driver.infraRetryReason(null, new Error('Chromium did not open its debugging port')), 'chrome-startup');
  assert.equal(driver.infraRetryReason(null, new Error('CDP open timeout')), 'chrome-startup');
  assert.equal(driver.infraRetryReason(null, new Error('no Chromium found (set CHROME to an installed browser)')), null);
  assert.equal(driver.infraRetryReason(null, new Error('device UI browser gate failed')), null);
});

test('a real assertion failure is returned fail-closed after one attempt with no retry', async () => {
  const report = { status: 'fail', cases: [{ name: 'panel-normal', status: 'fail', failures: [{ check: 'required-semantic', detail: 'Required semantic fact is missing or duplicated' }] }], interactions: [] };
  let calls = 0;
  const result = await driver.runWithInfraRetry(async () => { calls++; return report; }, 2);
  assert.equal(calls, 1, 'a real product failure must never be rerun');
  assert.equal(result.attempts, 1);
  assert.equal(result.retried, false);
  assert.equal(result.report, report);
  assert.equal(result.report.status, 'fail');
});

test('an infra retry is bounded to one fresh attempt and a second real failure still fails closed', async () => {
  const navTimeout = { status: 'fail', cases: [{ name: 'panel-normal', status: 'fail', failures: [{ check: 'browser', detail: 'page did not finish loading' }] }], interactions: [] };
  const passed = { status: 'pass', cases: [], interactions: [] };
  let calls = 0;
  const retries = [];
  const green = await driver.runWithInfraRetry(async () => (++calls === 1 ? navTimeout : passed), 2, async info => retries.push(info));
  assert.equal(green.report.status, 'pass');
  assert.equal(green.attempts, 2);
  assert.equal(green.retried, true);
  assert.deepEqual(retries, [{ reason: 'navigation-timeout', attempt: 1 }]);

  calls = 0;
  const realFailure = { status: 'fail', cases: [], interactions: [{ name: 'root-panel-and-navigation', status: 'fail', failures: [{ check: 'a11y', detail: 'navigation check failed' }] }] };
  const red = await driver.runWithInfraRetry(async () => (++calls === 1 ? navTimeout : realFailure), 2);
  assert.equal(red.report.status, 'fail', 'the second attempt may not turn an infra failure into a pass');
  assert.equal(red.attempts, 2);
  assert.equal(red.retried, true);
});

test('an unknown thrown error propagates without a retry', async () => {
  let calls = 0;
  const error = new Error('device UI browser gate exceeded eight minutes');
  await assert.rejects(driver.runWithInfraRetry(async () => { calls++; throw error; }, 2),
    thrown => thrown === error && thrown.attempts === 1 && thrown.retryReason === null);
  assert.equal(calls, 1);
});

// --- CI retry decision stays fail-closed -------------------------------------------------------
// The CI wrapper starts a fresh fixture process per attempt and asks the driver (not shell) for
// the decision. The four assertion rows seen in CI attempt 2 must never earn another attempt.
test('the CI retry decision uses the actual signature and never forgives a real assertion', () => {
  const dir = mkdtempSync(join(tmpdir(), 'device-ui-retry-decision-'));
  const runDir = join(dir, 'device-ui-ABCD');
  mkdirSync(runDir);
  const report = join(runDir, 'results.json');
  try {
    writeFileSync(report, JSON.stringify({ status: 'fail', cases: [], interactions: [
      { name: 'browser-script-errors', status: 'fail', count: 1,
        infrastructure: { events: [], commands: [], exceptions: ['other'] } },
    ] }));
    assert.equal(driver.retryReasonFromEvidence(dir), 'single-page-exception', 'the observed CI attempt-1 signature earns one fresh-process retry');

    writeFileSync(report, JSON.stringify({ status: 'fail', cases: [], interactions: [
      { name: 'session-goal-current-history-and-deep-links', status: 'fail', detail: 'receipt deep link did not open work' },
      { name: 'activity-filter-disclosure-and-run-detail', status: 'fail', detail: 'required interactive control missing or hidden' },
      { name: 'run-detail-controlled-failure-and-late-view-retirement', status: 'fail', detail: 'required interactive control missing or hidden' },
      { name: 'activity-abort-native-post-and-closed-record', status: 'fail', detail: 'the working transaction does not offer its native abort control' },
    ] }));
    assert.equal(driver.retryReasonFromEvidence(dir), '', 'real assertions stay red without a retry');
    const cli = spawnSync(process.execPath, [fileURLToPath(driverUrl), '--retry-reason', dir], { encoding: 'utf8' });
    assert.equal(cli.status, 0);
    assert.equal(cli.stdout.includes('single-page-exception'), false, 'the CLI decision agrees with the imported classifier');

    rmSync(report);
    writeFileSync(join(dir, 'driver.stderr.log'), 'Chromium did not open its debugging port\n');
    assert.equal(driver.retryReasonFromEvidence(dir), 'chrome-startup', 'a startup failure without a report is still a named infra signature');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

// --- 200% visual zoom: deterministic emulation and fail-closed measurement ---------------------
const zoomFacts = { scale: 2, visualWidth: 640, layoutWidth: 1280, documentWidth: 1280, clientWidth: 1280 };
const zoomOptions = { zoom: 2, cssWidth: 1280 };

test('200% visual zoom is accepted only when scale and visual width both halve', () => {
  assert.equal(driver.visualZoomFailure(zoomFacts, zoomOptions), null);
});

test('200% visual zoom rejects a runner that reports scale 1 or an unhalved visual viewport', () => {
  assert.match(driver.visualZoomFailure({ ...zoomFacts, scale: 1 }, zoomOptions), /visual viewport scale 1/);
  assert.match(driver.visualZoomFailure({ ...zoomFacts, visualWidth: 1280 }, zoomOptions), /visual viewport width 1280/);
});

test('200% visual zoom rejects horizontal overflow at the zoomed layout', () => {
  assert.match(driver.visualZoomFailure({ ...zoomFacts, documentWidth: 1300 }, zoomOptions), /horizontal overflow/);
});

// --- current-page marker settle: the rendered nav owns the token before layout capture ----------
// Artifact 47560980526 attempt-1: panel-files-failed at 390px reported ops-app-bar-current after a
// 1280px→390px viewport change; the resize-driven syncCurrentPage had not yet moved the single
// aria-current="page" token from the hidden desktop rail to the phone app bar.
const settledPhone = { narrow: true, appBar: 1, rail: 0, menu: 0, pageTokens: 1 };
const transientAfterResize = { narrow: true, appBar: 0, rail: 1, menu: 0, pageTokens: 1 };

test('phone current-page marker is settled only when the app bar owns the single token', () => {
  assert.equal(driver.currentPageMarkerFailure(settledPhone, 390), null);
});

test('a token left on the hidden rail after resize is detected as unsettled', () => {
  assert.match(driver.currentPageMarkerFailure(transientAfterResize, 390), /phone app bar/);
});

test('desktop rail ownership is the settled wide-width state', () => {
  assert.equal(driver.currentPageMarkerFailure({ narrow: false, appBar: 0, rail: 1, menu: 0, pageTokens: 1 }, 1280), null);
  assert.match(driver.currentPageMarkerFailure({ narrow: false, appBar: 1, rail: 0, menu: 0, pageTokens: 1 }, 1280), /desktop rail/);
});

test('two current-page tokens are never settled', () => {
  assert.match(driver.currentPageMarkerFailure({ narrow: true, appBar: 2, rail: 0, menu: 0, pageTokens: 2 }, 390), /2 current-page tokens/);
});

test('current-page marker wait polls until settled and reports last facts when it times out', async () => {
  const samples = [transientAfterResize, transientAfterResize, settledPhone];
  const cdp = { evaluate: async () => samples.shift() };
  const result = await driver.waitForCurrentPageMarker(cdp, 390, { timeout: 1000, interval: 1 });
  assert.equal(result.failure, null);
  assert.equal(result.attempts, 3);
  const stuck = { evaluate: async () => transientAfterResize };
  await assert.rejects(() => driver.waitForCurrentPageMarker(stuck, 390, { timeout: 20, interval: 1 }),
    /current-page marker did not settle.*rail=1/);
});

// Every CI failure of this gate (artifacts 47539232482 at 200% zoom, 47560980526 and 47562364357
// in Files) measured the document between the emulated metrics change and Chrome's async resize
// event; panel-workspace.js moves the single aria-current="page" token in that handler. The wait
// therefore belongs to the viewport change itself - the exact event - not to one capture site.
test('a viewport change arms a resize witness before the override and waits for the event', async () => {
  const calls = [];
  let width = 640;
  const cdp = {
    evaluate: async expression => {
      calls.push(['evaluate', expression]);
      if (expression === 'innerWidth') return width;
      if (String(expression).includes('__viewportResizeSeen')) return true;
      return undefined;
    },
    send: async (method, params) => { calls.push(['send', method, params.width]); width = params.width; },
    until: async (expression, detail) => { calls.push(['until', expression, detail]); },
  };
  await actions.viewport(cdp, 1280);
  const sendIndex = calls.findIndex(call => call[0] === 'send');
  const witnessIndex = calls.findIndex(call => call[0] === 'evaluate' && String(call[1]).includes('__viewportResizeWitness'));
  const untilIndex = calls.findIndex(call => call[0] === 'until');
  assert.ok(witnessIndex >= 0, 'the resize witness must be armed in the page');
  assert.ok(witnessIndex < sendIndex, 'the witness must be armed before the metrics override can dispatch its resize');
  assert.ok(untilIndex > sendIndex, 'the driver must wait for the resize event before any capture');
});

test('re-asserting the current width does not wait for a resize Chrome will not dispatch', async () => {
  const calls = [];
  const cdp = {
    evaluate: async expression => {
      calls.push(['evaluate', expression]);
      if (expression === 'innerWidth') return 1280;
      return false;
    },
    send: async (method, params) => { calls.push(['send', method, params.width]); },
    until: async expression => { calls.push(['until', expression]); },
  };
  await actions.viewport(cdp, 1280);
  assert.equal(calls.some(call => call[0] === 'until'), false);
});
