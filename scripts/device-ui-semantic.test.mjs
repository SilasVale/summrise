import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import {
  captureDeviceUiSemanticTree,
  checkDeviceUiSemanticTree,
  assertDeviceUiSemanticTree,
  deviceUiSemanticExpectations,
  panelNormalExpectation,
  panelBrowserExpectation,
  panelFilesExpectation,
  panelFilesPreviewExpectation,
  panelFileDiffExpectation,
  panelOperationsExpectation,
  panelMissingSessionExpectation,
  panelUnreadableAuditExpectation,
  panelEmptyAuditExpectation,
} from './device-ui-semantic.mjs';

const clone = value => structuredClone(value);
const has = (result, check) => result.failures.some(failure => failure.check === check);
const checks = result => result.failures.map(failure => failure.check);

function node(id, role, name, state = {}, parentId = 'content') {
  return {
    id, ...(parentId === null ? {} : { parentId }), role, name,
    selected: null, pressed: null, expanded: null, disabled: false, hidden: false, focusable: false,
    live: null, level: null, ...state,
  };
}

function validTree() {
  return {
    schemaVersion: 1,
    route: { path: '/panel', hash: '#machine-details' },
    viewport: { width: 1280, height: 900 },
    focus: null,
    nodes: [node('content', 'main', '', {}, null), node('page-heading', 'heading', 'This machine', { level: 1 })],
  };
}

test('valid SemanticTreeV1 parses and assertions return only failures', () => {
  const tree = validTree();
  assert.deepEqual(checkDeviceUiSemanticTree(tree), { failures: [] });
  assert.deepEqual(assertDeviceUiSemanticTree(tree, {
    required: [{ role: 'main', count: 1 }, { role: 'heading', name: 'This machine', level: 1 }],
    forbidden: [{ role: 'alert', name: 'Session missing is not in this workspace window.' }],
  }), { failures: [] });
});

test('validator rejects missing, extra, and malformed exact schema keys', () => {
  const malformed = [
    null,
    [],
    {},
    { ...validTree(), schemaVersion: 2 },
    { ...validTree(), unexpected: true },
    { ...validTree(), route: undefined },
    { ...validTree(), route: { path: '/panel', query: 'token=secret' } },
    { ...validTree(), route: { path: 'panel' } },
    { ...validTree(), route: { path: '/panel?token=secret' } },
    { ...validTree(), route: { path: '/panel', hash: 'token=secret' } },
    { ...validTree(), route: { path: '/panel', hash: '#token=secret' } },
    { ...validTree(), viewport: { width: 0, height: 900 } },
    { ...validTree(), viewport: { width: 1280, height: Infinity } },
    { ...validTree(), viewport: { width: 1280, height: 900, scale: 1 } },
    { ...validTree(), nodes: [] },
    { ...validTree(), nodes: [null] },
  ];
  for (const tree of malformed) assert.notDeepEqual(checkDeviceUiSemanticTree(tree).failures, []);
  const extraNodeKey = validTree();
  extraNodeKey.nodes[0].selector = 'main';
  assert.ok(has(checkDeviceUiSemanticTree(extraNodeKey), 'node-schema'));
  const missingNodeKey = validTree();
  delete missingNodeKey.nodes[0].disabled;
  assert.ok(has(checkDeviceUiSemanticTree(missingNodeKey), 'node-schema'));
});

test('validator rejects duplicate ids, dangling parents, self parents, and cycles', () => {
  const duplicate = validTree();
  duplicate.nodes.push({ ...duplicate.nodes[1] });
  assert.ok(has(checkDeviceUiSemanticTree(duplicate), 'duplicate-id'));

  const dangling = validTree();
  dangling.nodes[1].parentId = 'missing';
  assert.ok(has(checkDeviceUiSemanticTree(dangling), 'parent-reference'));

  const selfParent = validTree();
  selfParent.nodes[0].parentId = 'content';
  assert.ok(has(checkDeviceUiSemanticTree(selfParent), 'parent-cycle'));

  const cycle = validTree();
  cycle.nodes[0].parentId = 'page-heading';
  assert.ok(has(checkDeviceUiSemanticTree(cycle), 'parent-cycle'));
});

test('validator rejects invalid role, name, live, level, and state types without echoing payloads', () => {
  const invalid = [
    ['role', 'not-a-role'],
    ['role', 'Main'],
    ['name', 42],
    ['name', 'x'.repeat(161)],
    ['name', 'bad\u0000name'],
    ['live', 'urgent'],
    ['live', 'Polite'],
    ['level', 0],
    ['level', 7],
    ['level', 1.5],
    ['level', '1'],
    ['selected', 'true'],
    ['pressed', 'true'],
    ['expanded', 1],
    ['disabled', null],
    ['hidden', 'false'],
    ['focusable', 0],
  ];
  for (const [key, value] of invalid) {
    const tree = validTree();
    tree.nodes[1][key] = value;
    const result = checkDeviceUiSemanticTree(tree);
    assert.notDeepEqual(result.failures, [], key);
    assert.equal(JSON.stringify(result).includes('bad\u0000name'), false);
  }
});

test('validator bounds ids, routes, node counts, and focus references', () => {
  for (const mutate of [
    tree => { tree.nodes[0].id = 'x'.repeat(161); },
    tree => { tree.nodes[0].id = 'not safe'; },
    tree => { tree.route.path = '/' + 'x'.repeat(512); },
    tree => { tree.route.hash = '#' + 'x'.repeat(128); },
    tree => { tree.nodes = Array.from({ length: 2001 }, (_, index) => node(`n-${index}`, 'generic', '')); },
    tree => { tree.focus = { id: 'missing', role: 'button', name: 'Go' }; },
    tree => { tree.focus = { id: 'page-heading', role: 'button', name: 'This machine' }; },
    tree => { tree.focus = { id: 'page-heading', role: 'heading', name: 'Wrong', extra: true }; },
  ]) {
    const tree = validTree();
    mutate(tree);
    assert.notDeepEqual(checkDeviceUiSemanticTree(tree).failures, []);
  }
});

test('privacy-sensitive field names fail closed anywhere and diagnostics never echo values', () => {
  for (const key of ['value', 'textContent', 'href', 'query', 'token', 'terminal']) {
    const tree = validTree();
    tree.nodes[0][key] = 'sensitive-payload';
    const result = checkDeviceUiSemanticTree(tree);
    assert.ok(has(result, 'sensitive-field'), key);
    assert.equal(JSON.stringify(result).includes('sensitive-payload'), false);
    assert.equal(Object.keys(result).some(name => ['value', 'textContent', 'href', 'query', 'token', 'terminal'].includes(name)), false);
  }
  const nested = validTree();
  nested.route.path = '/panel';
  nested.route.extra = { payload: { token: 'sensitive-payload' } };
  const result = checkDeviceUiSemanticTree(nested);
  assert.ok(has(result, 'sensitive-field'));
  assert.equal(JSON.stringify(result).includes('sensitive-payload'), false);
});

test('capture-error shape is exact and fails closed', () => {
  const error = { schemaVersion: 1, captureError: 'semantic-capture-failed' };
  assert.deepEqual(checks(checkDeviceUiSemanticTree(error)), ['capture-error']);
  assert.deepEqual(checks(checkDeviceUiSemanticTree({ ...error, nodes: [] })), ['schema']);
  assert.deepEqual(checks(checkDeviceUiSemanticTree({ schemaVersion: 1, captureError: 'other' })), ['schema']);
});

test('focus must reference a captured node with matching role and name', () => {
  const tree = validTree();
  tree.focus = { id: 'page-heading', role: 'heading', name: 'This machine' };
  assert.deepEqual(checkDeviceUiSemanticTree(tree), { failures: [] });
  tree.focus.name = 'Different';
  assert.ok(has(checkDeviceUiSemanticTree(tree), 'focus-reference'));
});

// Minimal DOM infrastructure: the production capture is serialized and executed with only browser
// globals. No product page, browser driver, network, or module closure is supplied to it.
class FakeText {
  constructor(data) { this.nodeType = 3; this.data = data; this.parentElement = null; }
}

class FakeClassList {
  constructor(element) { this.element = element; }
  contains(name) { return (this.element.getAttribute('class') || '').split(/\s+/).includes(name); }
}

class FakeElement {
  constructor(localName, attributes = {}) {
    this.nodeType = 1;
    this.localName = localName;
    this.tagName = localName.toUpperCase();
    this.attributes = new Map(Object.entries(attributes).map(([key, value]) => [key, String(value)]));
    this.childNodes = [];
    this.parentElement = null;
    this.ownerDocument = null;
    this.classList = new FakeClassList(this);
    this.style = { display: 'block', visibility: 'visible', contentVisibility: 'visible' };
    this.disabled = this.hasAttribute('disabled');
    this.selected = this.hasAttribute('selected');
    this._tabIndex = this.hasAttribute('tabindex') ? Number(this.getAttribute('tabindex')) : null;
  }
  append(...children) {
    for (const child of children) {
      child.parentElement = this;
      if (child instanceof FakeElement) child.attachDocument(this.ownerDocument);
      this.childNodes.push(child);
    }
    return this;
  }
  attachDocument(document) {
    this.ownerDocument = document;
    for (const child of this.childNodes) if (child instanceof FakeElement) child.attachDocument(document);
  }
  get children() { return this.childNodes.filter(child => child.nodeType === 1); }
  get id() { return this.getAttribute('id') || ''; }
  get className() { return this.getAttribute('class') || ''; }
  get hidden() { return this.hasAttribute('hidden'); }
  get open() { return this.hasAttribute('open'); }
  get labels() {
    if (!this.ownerDocument || !this.id) return [];
    return this.ownerDocument.elements.filter(element => element.localName === 'label'
      && (element.getAttribute('for') === this.id || element.contains(this)));
  }
  get tabIndex() {
    if (this._tabIndex !== null) return this._tabIndex;
    return ['button', 'input', 'select', 'textarea', 'summary', 'a'].includes(this.localName) ? 0 : -1;
  }
  get textContent() { throw new Error('capture must not read textContent'); }
  get value() { throw new Error('capture must not read input values'); }
  getAttribute(name) { return this.attributes.has(name) ? this.attributes.get(name) : null; }
  hasAttribute(name) { return this.attributes.has(name); }
  setAttribute(name, value) { this.attributes.set(name, String(value)); }
  removeAttribute(name) { this.attributes.delete(name); }
  remove() {
    if (!this.parentElement) return;
    this.parentElement.childNodes = this.parentElement.childNodes.filter(child => child !== this);
    this.parentElement = null;
  }
  contains(other) {
    for (let current = other; current; current = current.parentElement) if (current === this) return true;
    return false;
  }
  closest(selector) {
    if (selector === '#browser-targets') {
      for (let current = this.parentElement; current; current = current.parentElement) {
        if (current.id === 'browser-targets') return current;
      }
      return null;
    }
    if (selector === '[inert],[aria-hidden="true"]') {
      for (let current = this; current; current = current.parentElement) {
        if (current.hasAttribute('inert') || current.getAttribute('aria-hidden') === 'true') return current;
      }
      return null;
    }
    throw new Error('unsupported fake selector');
  }
}

class FakeDocument {
  constructor() {
    this.documentElement = new FakeElement('html');
    this.body = new FakeElement('body');
    this.documentElement.append(this.body);
    this.documentElement.attachDocument(this);
    this.activeElement = this.body;
    this.location = { pathname: '/panel', hash: '' };
    this.defaultView = { getComputedStyle: element => element.style };
  }
  get elements() {
    const result = [];
    const visit = element => { result.push(element); for (const child of element.children) visit(child); };
    visit(this.documentElement);
    return result;
  }
  getElementById(id) { return this.elements.find(element => element.id === id) || null; }
}

const element = (tag, attributes, ...children) => new FakeElement(tag, attributes).append(...children);
const text = value => new FakeText(value);

function captureFixtureDocument() {
  const document = new FakeDocument();
  const main = element('main', { id: 'content', tabindex: '-1', 'data-semantic-id': 'panel-main' },
    element('h1', {}, text('This machine')),
    element('section', { 'aria-label': 'AI activity' },
      element('label', { for: 'session-select' }, text('Activity filter')),
      element('select', { id: 'session-select' },
        element('option', { value: 'machine', selected: true }, text('Unattributed work')),
        element('option', { value: 'session-current' }, text('pty session-current'))),
      element('p', { role: 'alert' }, text('Session missing is not in this workspace window. No other Session was substituted.'))),
    element('section', { 'aria-label': 'Live view' },
      element('span', { id: 'workspace-status', role: 'status', 'aria-live': 'polite' }, text('Live')),
      element('button', { id: 'follow-current', 'aria-pressed': 'true' }, text('Following live')),
      element('div', { role: 'tablist', 'aria-label': 'Live resource' },
        element('button', { id: 'terminal-tab', role: 'tab', 'aria-selected': 'true' }, text('Terminal')),
        element('button', { id: 'browser-tab', role: 'tab', 'aria-selected': 'false' }, text('Browser')),
        element('button', { id: 'files-tab', role: 'tab', 'aria-selected': 'false' }, text('Files')),
        element('button', { id: 'ops-tab', role: 'tab', 'aria-selected': 'false' }, text('Operations'))),
      element('section', { id: 'terminal-pane', role: 'tabpanel', 'aria-labelledby': 'terminal-tab' },
        element('div', { id: 'terminal' },
          element('h3', {}, text('Terminal')),
          element('button', { id: 'term-pty' }, text('New pty')),
          element('input', { id: 'term-port', 'aria-label': 'Serial port', value: 'sensitive-input-value' }),
          element('textarea', { 'aria-label': 'Notes' }, text('sensitive-textarea-value')),
          element('pre', {}, text('sensitive-pre-value')),
          element('script', {}, text('sensitive-script-value')),
          element('style', {}, text('sensitive-style-value')),
          element('canvas', {}, text('sensitive-canvas-value')),
          element('div', { class: 'xterm' }, text('sensitive-terminal-value')),
          element('terminal', {}, text('sensitive-terminal-element-value')),
          element('p', { role: 'status' }, text('Open a pty or serial session with the controls above.')))),
      element('section', { id: 'browser-pane', role: 'tabpanel', 'aria-labelledby': 'browser-tab', hidden: true },
        element('select', { id: 'browser-targets', 'aria-label': 'Browser tab' },
          element('option', { selected: true }, text('sensitive-browser-target'))),
        element('input', { id: 'browser-address', 'aria-label': 'Browser address', value: 'https://example.test/?token=sensitive-query' }),
        element('button', { id: 'browser-open' }, text('Open new tab')),
        element('p', { role: 'status', 'aria-live': 'polite' }, text('Browser idle'))),
      element('section', { id: 'files-pane', role: 'tabpanel', 'aria-labelledby': 'files-tab', hidden: true },
        element('nav', { 'aria-label': 'Workspace breadcrumbs' },
          element('button', { 'data-path': '', 'aria-current': 'page', disabled: true }, text('workspace'))),
        element('p', { role: 'status', 'aria-live': 'polite' }, text('Loading workspace files…')),
        element('ul', { 'aria-label': 'Workspace files' }, element('li', {}, text('README.md')))),
      element('section', { id: 'ops-pane', role: 'tabpanel', 'aria-labelledby': 'ops-tab', hidden: true },
        element('p', { role: 'status', 'aria-live': 'polite' }, text('Loading operations…')),
        element('ul', { 'aria-label': 'Operations' }, element('li', {}, text('Operation')))),
      element('div', { hidden: true }, element('p', { role: 'alert' }, text('sensitive-hidden-value'))),
      element('div', { inert: true }, element('p', { role: 'alert' }, text('sensitive-inert-value'))),
      element('div', { 'aria-hidden': 'true' }, element('p', { role: 'alert' }, text('sensitive-aria-hidden-value')))));
  document.body.append(element('nav', { 'aria-label': 'Local navigation' }, element('a', { href: '/panel?token=sensitive-href' }, text('This machine'))), main);
  document.activeElement = document.getElementById('follow-current');
  document.location = {
    pathname: '/__ui-fixtures/panel-normal', hash: '#machine-details',
    get href() { throw new Error('capture must not read href'); },
    get search() { throw new Error('capture must not read URL query'); },
  };
  return document;
}

function serializedCapture(document, overrides = {}) {
  const expression = `(${captureDeviceUiSemanticTree.toString()})()`;
  const value = runInNewContext(expression, {
    document,
    location: document.location,
    innerWidth: 1280,
    innerHeight: 900,
    getComputedStyle: element => element.style,
    ...overrides,
  });
  return JSON.parse(JSON.stringify(value));
}

test('serialized capture is self-contained and computes semantic identity, names, states, and parents', () => {
  const tree = serializedCapture(captureFixtureDocument());
  assert.equal(tree.captureError, undefined);
  assert.deepEqual(checkDeviceUiSemanticTree(tree), { failures: [] });
  assert.deepEqual(tree.route, { path: '/__ui-fixtures/panel-normal', hash: '#machine-details' });
  assert.deepEqual(tree.viewport, { width: 1280, height: 900 });
  assert.deepEqual(tree.focus, { id: 'follow-current', role: 'button', name: 'Following live' });

  const byId = id => tree.nodes.find(item => item.id === id);
  assert.equal(byId('panel-main').role, 'main', 'data-semantic-id precedes the DOM id');
  assert.equal(byId('session-select').name, 'Activity filter');
  assert.equal(byId('session-select').parentId, tree.nodes.find(item => item.role === 'region' && item.name === 'AI activity').id);
  assert.equal(byId('workspace-status').live, 'polite');
  assert.equal(byId('follow-current').selected, null, 'aria-pressed does not overload selection');
  assert.equal(byId('follow-current').pressed, true);
  assert.equal(byId('terminal-tab').selected, true);
  assert.equal(byId('browser-tab').selected, false);
  assert.equal(byId('files-tab').disabled, false);
  assert.equal(byId('files-tab').name, 'Files');
  assert.equal(byId('terminal-pane').name, 'Terminal');
  assert.equal(byId('terminal-pane').hidden, false);
  assert.equal(byId('browser-pane').hidden, true);
  assert.equal(byId('browser-pane').name, '', 'hidden subtrees contribute no text');
  assert.equal(tree.nodes.find(item => item.role === 'heading' && item.name === 'This machine').level, 1);
  assert.equal(tree.nodes.find(item => item.role === 'option' && item.name === 'Unattributed work').selected, true);
  assert.equal(tree.nodes.find(item => item.role === 'region' && item.name === 'AI activity').parentId, 'panel-main');
});

test('serialized capture excludes sensitive subtrees, values, hrefs, queries, and hidden text', () => {
  const tree = serializedCapture(captureFixtureDocument());
  const serialized = JSON.stringify(tree);
  for (const payload of [
    'sensitive-input-value', 'sensitive-textarea-value', 'sensitive-pre-value', 'sensitive-script-value',
    'sensitive-style-value', 'sensitive-canvas-value', 'sensitive-terminal-value',
    'sensitive-terminal-element-value', 'sensitive-query', 'sensitive-href', 'sensitive-hidden-value',
    'sensitive-inert-value', 'sensitive-aria-hidden-value', 'sensitive-browser-target',
  ]) assert.equal(serialized.includes(payload), false, payload);
  for (const key of ['value', 'textContent', 'href', 'query', 'token', 'terminal']) {
    assert.equal(Object.keys(tree).includes(key), false);
    assert.equal(tree.nodes.some(item => Object.keys(item).includes(key)), false);
  }
  assert.deepEqual(checkDeviceUiSemanticTree(tree), { failures: [] });
});

test('capture names are bounded and fallback ids are deterministic and unique', () => {
  const document = captureFixtureDocument();
  document.getElementById('workspace-status').childNodes = [];
  document.getElementById('workspace-status').append(text('status '.repeat(100)));
  const first = serializedCapture(document);
  const second = serializedCapture(document);
  assert.deepEqual(first, second);
  const ids = first.nodes.map(item => item.id);
  assert.equal(new Set(ids).size, ids.length);
  assert.ok(first.nodes.every(item => item.name.length <= 160));
  assert.ok(first.nodes.every(item => item.id.length <= 160));
  assert.ok(first.nodes.filter(item => item.id.startsWith('semantic-')).length > 0);
  assert.deepEqual(checkDeviceUiSemanticTree(first), { failures: [] });
});

test('capture fails closed on duplicate ids and extractor errors without partial data', () => {
  const duplicate = captureFixtureDocument();
  duplicate.getElementById('browser-tab').setAttribute('id', 'terminal-tab');
  assert.deepEqual(serializedCapture(duplicate), { schemaVersion: 1, captureError: 'semantic-capture-failed' });

  const document = captureFixtureDocument();
  const result = serializedCapture(document, { getComputedStyle: () => { throw new Error('sensitive-error-detail'); } });
  assert.deepEqual(result, { schemaVersion: 1, captureError: 'semantic-capture-failed' });
  assert.equal(JSON.stringify(result).includes('sensitive-error-detail'), false);
});

test('capture fails closed on invalid ARIA state instead of emitting a partial tree', () => {
  const document = captureFixtureDocument();
  document.getElementById('workspace-status').setAttribute('aria-live', 'urgent');
  assert.deepEqual(serializedCapture(document), { schemaVersion: 1, captureError: 'semantic-capture-failed' });
});

test('ordinary paragraph and generic page text never become accessible names', () => {
  const document = captureFixtureDocument();
  document.getElementById('content').append(
    element('p', {}, text('sensitive-paragraph-value')),
    element('div', {}, text('sensitive-generic-value')),
    element('p', { role: 'status' }, text('Bounded status text')));
  const tree = serializedCapture(document);
  const serialized = JSON.stringify(tree);
  assert.equal(serialized.includes('sensitive-paragraph-value'), false);
  assert.equal(serialized.includes('sensitive-generic-value'), false);
  assert.equal(tree.nodes.find(item => item.role === 'status' && item.name === 'Bounded status text')?.live, 'polite');
});

test('explicit heading roles use numeric aria-level and unknown roles fail closed', () => {
  const document = captureFixtureDocument();
  document.getElementById('content').append(element('div', { role: 'heading', 'aria-level': '3', 'aria-label': 'Custom heading' }));
  const tree = serializedCapture(document);
  assert.equal(tree.captureError, undefined);
  assert.equal(tree.nodes.find(item => item.name === 'Custom heading')?.level, 3);

  document.getElementById('content').append(element('p', { role: 'not-a-role' }, text('must not be captured')));
  assert.deepEqual(serializedCapture(document), { schemaVersion: 1, captureError: 'semantic-capture-failed' });
});

test('capture omits textarea defaults even inside an allowed content name', () => {
  const document = captureFixtureDocument();
  document.getElementById('content').append(element('button', {}, text('Save'), element('textarea', {}, text('sensitive-textarea-child'))));
  const tree = serializedCapture(document);
  assert.equal(JSON.stringify(tree).includes('sensitive-textarea-child'), false);
  assert.equal(tree.nodes.find(item => item.role === 'button' && item.hidden === false
    && item.id.startsWith('semantic-button-'))?.name, 'Save');
});

test('visible Browser target options retain role and selection but never expose title or URL labels', () => {
  const document = captureFixtureDocument();
  document.getElementById('browser-pane').removeAttribute('hidden');
  const targets = document.getElementById('browser-targets');
  targets.childNodes = [];
  targets.append(element('option', { selected: true }, text('Secret page title — https://example.test/private?accessToken=secret#fragment')));
  const tree = serializedCapture(document);
  assert.equal(tree.captureError, undefined);
  const option = tree.nodes.find(item => item.role === 'option' && item.parentId === 'browser-targets');
  assert.equal(option.name, '');
  assert.equal(option.selected, true);
  assert.equal(option.hidden, false);
  const serialized = JSON.stringify(tree);
  assert.equal(serialized.includes('Secret page title'), false);
  assert.equal(serialized.includes('https://example.test/private'), false);
  assert.equal(serialized.includes('accessToken'), false);
  assert.deepEqual(checkDeviceUiSemanticTree(tree), { failures: [] });
});

test('capture rejects query- or token-bearing accessible names and route fragments', () => {
  for (const name of [
    'Open https://example.test/?token=secret', 'session=secret', 'Bearer secret-token', 'command=secret',
    'accessToken=secret', 'api_key=secret', 'token-like-fragment', 'client_secret=secret',
    'Authorization: Bearer secret', 'password=secret', 'token=abc', 'clientSecret=abc', 'credential=abc',
    'myToken', 'secretKey', 'tokenValue', 'mySecretKey', 'privateKey', 'access_key', 'aws_access_key_id',
    'myPrivateKey', 'myPrivateKey=secret', 'myApiKey', 'myApiKey=secret',
    'myAccessKey', 'myAccessKey=secret', 'mySecretKey=secret',
    'myAccessToken', 'myAccessToken=secret', 'myRefreshToken', 'myRefreshToken=secret',
    'mySessionToken', 'mySessionToken=secret', 'myAuthToken', 'myAuthToken=secret',
  ]) {
    const document = captureFixtureDocument();
    document.getElementById('content').append(element('button', { 'aria-label': name }, text('Open')));
    assert.deepEqual(serializedCapture(document), { schemaVersion: 1, captureError: 'semantic-capture-failed' }, name);
  }
  for (const name of ['Exit=0', 'Secretary', 'Tokenized', 'secretary', 'tokenized']) {
    const document = captureFixtureDocument();
    document.getElementById('content').append(element('button', { id: 'Tokenized', 'aria-label': name }, text(name)));
    const tree = serializedCapture(document);
    assert.equal(tree.captureError, undefined, name);
    assert.equal(tree.nodes.find(item => item.id === 'Tokenized').name, name);
  }
  const document = captureFixtureDocument();
  document.location.hash = '#token=secret';
  assert.deepEqual(serializedCapture(document), { schemaVersion: 1, captureError: 'semantic-capture-failed' });
});

test('capture applies sensitive-text policy to route path, hash, and stable ids', () => {
  for (const [field, value] of [
    ['pathname', '/panel/accessToken=secret'],
    ['hash', '#token-abc'],
    ['hash', '#api_key=secret'],
  ]) {
    const document = captureFixtureDocument();
    document.location[field] = value;
    assert.deepEqual(serializedCapture(document), { schemaVersion: 1, captureError: 'semantic-capture-failed' }, `${field}: ${value}`);
  }
  for (const id of ['credential-like-id', 'client-secret-id', 'accessToken']) {
    const document = captureFixtureDocument();
    document.getElementById('content').append(element('button', { id }, text('Open')));
    assert.deepEqual(serializedCapture(document), { schemaVersion: 1, captureError: 'semantic-capture-failed' }, id);
  }
});

test('Node validator applies the same strict sensitive-text policy as capture', () => {
  for (const name of [
    'https://example.test/?accessToken=secret', 'api_key=secret', 'token-like-fragment',
    'client_secret=secret', 'Authorization: Bearer secret', 'password=secret',
    'token=abc', 'clientSecret=abc', 'credential=abc', 'myToken', 'secretKey', 'tokenValue', 'mySecretKey',
    'privateKey', 'access_key', 'aws_access_key_id',
    'myPrivateKey', 'myPrivateKey=secret', 'myApiKey', 'myApiKey=secret',
    'myAccessKey', 'myAccessKey=secret', 'mySecretKey=secret',
    'myAccessToken', 'myAccessToken=secret', 'myRefreshToken', 'myRefreshToken=secret',
    'mySessionToken', 'mySessionToken=secret', 'myAuthToken', 'myAuthToken=secret',
  ]) {
    const tree = validTree();
    tree.nodes[1].name = name;
    const result = checkDeviceUiSemanticTree(tree);
    assert.ok(has(result, 'sensitive-text'), name);
    assert.equal(JSON.stringify(result).includes(name), false);
  }
  for (const name of ['Exit=0', 'Secretary', 'Tokenized', 'secretary', 'tokenized']) {
    const tree = validTree();
    tree.nodes[1].name = name;
    assert.deepEqual(checkDeviceUiSemanticTree(tree), { failures: [] }, name);
  }
});

test('camelCase Key compounds are benign unless a sensitive stem precedes the Key', () => {
  for (const name of ['HotKey', 'TurnKey', 'KeyValue', 'keyValue']) {
    const document = captureFixtureDocument();
    document.getElementById('content').append(element('button', { 'aria-label': name }, text('Open')));
    const tree = serializedCapture(document);
    assert.equal(tree.captureError, undefined, name);
    assert.equal(tree.nodes.some(item => item.role === 'button' && item.name === name), true, name);

    const valid = validTree();
    valid.nodes[1].name = name;
    assert.deepEqual(checkDeviceUiSemanticTree(valid), { failures: [] }, name);
  }
  for (const name of [
    'PrivateKey', 'ApiKey', 'AccessKey', 'AwsKey', 'AuthKey', 'AccountKey',
    'SigningKey', 'EncryptionKey', 'SessionKey', 'mySessionKey', 'SecretKey',
    'PrivateKey=secret', 'mySessionKey=secret',
  ]) {
    const document = captureFixtureDocument();
    document.getElementById('content').append(element('button', { 'aria-label': name }, text('Open')));
    assert.deepEqual(serializedCapture(document), { schemaVersion: 1, captureError: 'semantic-capture-failed' }, name);

    const tree = validTree();
    tree.nodes[1].name = name;
    const result = checkDeviceUiSemanticTree(tree);
    assert.ok(has(result, 'sensitive-text'), name);
    assert.equal(JSON.stringify(result).includes(name), false);
  }
});

test('Node validator scans route, focus id, and every node id for sensitive text', () => {
  const mutations = [
    tree => { tree.route.path = '/panel/accessToken=secret'; },
    tree => { tree.route.hash = '#token-abc'; },
    tree => { tree.route.hash = '#api_key=secret'; },
    tree => { tree.focus = { id: 'credential-like-id', role: 'heading', name: 'This machine' }; },
    tree => { tree.nodes[0].id = 'credential-like-id'; },
    tree => { tree.nodes[1].id = 'client-secret-id'; },
  ];
  for (const mutate of mutations) {
    const tree = validTree();
    mutate(tree);
    const result = checkDeviceUiSemanticTree(tree);
    assert.ok(has(result, 'sensitive-text'));
    assert.equal(JSON.stringify(result).includes('secret'), false);
    assert.equal(JSON.stringify(result).includes('credential'), false);
  }
});

test('presentation roles suppress native semantics and hidden inputs contribute no node', () => {
  const document = captureFixtureDocument();
  document.getElementById('content').append(
    element('button', { role: 'presentation', 'aria-label': 'Decorative action' }, text('Decorative action')),
    element('input', { type: 'hidden', value: 'sensitive-hidden-input' }));
  const tree = serializedCapture(document);
  assert.equal(tree.captureError, undefined);
  assert.equal(tree.nodes.some(item => item.name === 'Decorative action'), false);
  assert.equal(tree.nodes.some(item => item.role === 'none' || item.role === 'presentation'), false);
  assert.equal(JSON.stringify(tree).includes('sensitive-hidden-input'), false);
});

function panelTree({ view = 'work', selection = 'current', audit = 'normal' } = {}) {
  const browser = view === 'browser';
  const filesPreview = view === 'files-preview';
  const filesDiff = view === 'files-diff';
  const files = view === 'files' || filesPreview || filesDiff;
  const operations = view === 'operations';
  const isLive = browser || files || operations || view === 'terminal';
  const nodes = [
    node('content', 'main', '', {}, null),
    node('sidebar', 'complementary', 'This machine workspace'),
    node('route-nav', 'navigation', 'Local navigation', {}, 'sidebar'),
    node('route-panel', 'link', 'Summrise', {}, 'route-nav'),
    node('route-activity', 'link', 'Activity', {}, 'route-nav'),
    node('view-nav', 'navigation', 'Workspace views', {}, 'sidebar'),
    node('view-overview', 'link', 'Overview', {}, 'view-nav'),
    node('view-work', 'link', 'Work', {}, 'view-nav'),
    node('view-live', 'link', 'Live', {}, 'view-nav'),
    node('view-machine', 'link', 'Machine', {}, 'view-nav'),
    node('page-heading', 'heading', 'Overview', { level: 1 }),
    node('page-footer', 'contentinfo', ''),
    node('machine-details-link', 'link', 'Machine details', {}, 'page-footer'),
    ...(!isLive ? [
      node('workspace-events', 'region', 'AI activity'),
      node('session-select', 'combobox', 'Activity filter'),
      node('activity-heading', 'heading', 'AI activity', { level: 2 }, 'workspace-events'),
      node('session-rail', 'navigation', 'Workspace sessions', {}, 'workspace-events'),
      node('activity-list', 'list', 'AI activity events', {}, 'workspace-events'),
    ] : [
      node('workspace-live', 'region', 'Live view'),
      node('live-heading', 'heading', 'Live view', { level: 2 }, 'workspace-live'),
      node('workspace-status', 'status', 'Live', { live: 'polite' }),
      node('follow-current', 'button', 'Following live', { pressed: true, focusable: true }),
      node('live-tabs', 'tablist', 'Live resource'),
      node('terminal-tab', 'tab', 'Terminal', { selected: !browser && !files && !operations, focusable: true }),
      node('browser-tab', 'tab', 'Browser', { selected: browser, focusable: true }),
      node('files-tab', 'tab', 'Files', { selected: files, focusable: true }),
      node('operations-tab', 'tab', 'Operations', { selected: operations, focusable: true }),
      node('terminal-pane', 'tabpanel', browser || files || operations ? '' : 'Terminal', { hidden: browser || files || operations }),
      node('browser-pane', 'tabpanel', browser ? 'Browser' : '', { hidden: !browser }),
      node('files-pane', 'tabpanel', files ? 'Files' : '', { hidden: !files }),
      node('operations-pane', 'tabpanel', operations ? 'Operations' : '', { hidden: !operations }),
    ]),
  ];
  if (!isLive && selection === 'current') {
    nodes.push(node('machine-option', 'option', 'Unattributed work', { selected: false }, 'session-select'));
    nodes.push(node('current-option', 'option', 'pty session-current', { selected: true }, 'session-select'));
  } else if (!isLive && selection === 'machine') {
    nodes.push(node('machine-option', 'option', 'Unattributed work', { selected: true }, 'session-select'));
  } else if (!isLive && selection === 'missing') {
    nodes.push(node('machine-option', 'option', 'Unattributed work', { selected: false }, 'session-select'));
    nodes.push(node('missing-option', 'option', 'Missing session missing-current', { selected: true }, 'session-select'));
    nodes.push(node('missing-alert', 'alert', 'Session missing-current is not in this workspace window. No other Session was substituted.', { live: 'assertive' }));
  }
  if (files) {
    nodes.push(
      node('files-breadcrumbs', 'navigation', 'Workspace breadcrumbs', {}, 'files-pane'),
      node('files-root', 'button', 'workspace', { disabled: true }, 'files-breadcrumbs'),
      node('files-list', 'list', 'Workspace files', {}, 'files-pane'),
      node('files-row', 'listitem', 'README.md File 12 bytes', {}, 'files-list'),
      node('files-status', 'status', '3 entries in this directory.', { live: 'polite' }, 'files-pane'),
    );
  }
  if (filesPreview) {
    // T7 renders these only after a bounded preview succeeds: a second live status in the Files
    // tabpanel, an enabled Close preview button, and a per-file button named "Preview <name>".
    nodes.push(
      node('files-preview-status', 'status', 'Workspace preview ready.', { live: 'polite' }, 'files-pane'),
      node('files-preview-close', 'button', 'Close preview', { disabled: false, focusable: true }, 'files-pane'),
      node('files-preview-open', 'button', 'Preview README.md', { focusable: true }, 'files-list'),
    );
  }
  if (filesDiff) {
    // Task 7 renders a second live status and Close diff in the Files tabpanel plus a per-write-row
    // button in AI activity. The <pre> is an excluded tag, so this fixture carries no diff content.
    nodes.push(
      node('file-diff-status', 'status', 'Workspace diff ready.', { live: 'polite' }, 'files-pane'),
      node('file-diff-close', 'button', 'Close diff', { disabled: false, focusable: true }, 'files-pane'),
      node('file-diff-button', 'button', 'Show what changed', { focusable: true }, 'content'),
    );
  }
  if (operations) {
    // T5 renders one live status in the Operations tabpanel and a list of named operation rows.
    nodes.push(
      node('operations-status', 'status', '3 operations in this view.', { live: 'polite' }, 'operations-pane'),
      node('operations-list', 'list', 'Operations', {}, 'operations-pane'),
      node('operations-row', 'listitem', 'runs Ran a command Working', {}, 'operations-list'),
    );
  }
  if (browser) {
    nodes.push(
      node('browser-targets', 'combobox', 'Browser tab', {}, 'browser-pane'),
      node('browser-target-option', 'option', '', { selected: true }, 'browser-targets'),
      node('browser-address', 'textbox', 'Browser address', { focusable: true }, 'browser-pane'),
      node('browser-open', 'button', 'Open new tab', { focusable: true }, 'browser-pane'),
      node('browser-controls', 'group', 'Browser controls', {}, 'browser-pane'),
      node('browser-navigate', 'button', 'Navigate', { focusable: true }, 'browser-controls'),
      node('browser-close', 'button', 'Close tab', { focusable: true }, 'browser-controls'),
      node('browser-stop', 'button', 'Stop browser', { focusable: true }, 'browser-controls'),
      node('browser-operation', 'status', 'Browser idle', { live: 'polite' }, 'browser-pane'),
      node('browser-status', 'status', 'No browser action yet.', { live: 'polite' }, 'browser-pane'),
    );
  }
  if (audit === 'unreadable') nodes.push(node('workspace-unreadable', 'status', "The activity record could not be read. Nothing is shown until it is available.", { live: 'polite' }));
  if (audit === 'empty') nodes.push(node('workspace-empty', 'status', 'No call has been recorded on this machine yet.', { live: 'polite' }));
  return { schemaVersion: 1, route: { path: '/panel' }, viewport: { width: 1280, height: 900 }, focus: null, nodes };
}

const presetCases = [
  ['panelNormalExpectation', panelNormalExpectation, () => panelTree({ view: 'terminal' })],
  ['panelBrowserExpectation', panelBrowserExpectation, () => panelTree({ view: 'browser', selection: 'machine' })],
  ['panelFilesExpectation', panelFilesExpectation, () => panelTree({ view: 'files', selection: 'machine' })],
  ['panelFilesPreviewExpectation', panelFilesPreviewExpectation, () => panelTree({ view: 'files-preview', selection: 'machine' })],
  ['panelFileDiffExpectation', panelFileDiffExpectation, () => panelTree({ view: 'files-diff', selection: 'machine' })],
  ['panelOperationsExpectation', panelOperationsExpectation, () => panelTree({ view: 'operations', selection: 'machine' })],
  ['panelMissingSessionExpectation', panelMissingSessionExpectation, () => panelTree({ selection: 'missing' })],
  ['panelUnreadableAuditExpectation', panelUnreadableAuditExpectation, () => panelTree({ selection: 'machine', audit: 'unreadable' })],
  ['panelEmptyAuditExpectation', panelEmptyAuditExpectation, () => panelTree({ selection: 'machine', audit: 'empty' })],
];

test('Browser preset counts only the selected Browser tab, not a selected Browser target', () => {
  const tree = panelTree({ view: 'browser', selection: 'machine' });
  assert.equal(tree.nodes.filter(item => item.role === 'tab' && item.selected === true).length, 1);
  assert.deepEqual(assertDeviceUiSemanticTree(tree, panelBrowserExpectation), { failures: [] });

  const duplicateTab = clone(tree);
  const tab = duplicateTab.nodes.find(item => item.role === 'tab' && item.selected === true);
  duplicateTab.nodes.push({ ...tab, id: 'duplicate-selected-tab' });
  assert.ok(has(assertDeviceUiSemanticTree(duplicateTab, panelBrowserExpectation), 'required-semantic'));
});

test('all expectation presets are exported and accept their representative semantic trees', () => {
  // The ordered key set is pinned here: a new preset must be registered in the SAME commit as its
  // expectation, or the first whole-branch gate fails on 8-vs-9 drift (Stage 3's 6-vs-8 lesson).
  assert.deepEqual(Object.keys(deviceUiSemanticExpectations), [
    'panelNormal', 'panelBrowser', 'panelFiles', 'panelFilesPreview', 'panelOperations',
    'panelMissingSession', 'panelUnreadableAudit', 'panelEmptyAudit', 'panelFileDiff',
  ]);
  assert.equal(deviceUiSemanticExpectations.panelNormal, panelNormalExpectation);
  assert.equal(deviceUiSemanticExpectations.panelBrowser, panelBrowserExpectation);
  assert.equal(deviceUiSemanticExpectations.panelFiles, panelFilesExpectation);
  assert.equal(deviceUiSemanticExpectations.panelFilesPreview, panelFilesPreviewExpectation);
  assert.equal(deviceUiSemanticExpectations.panelFileDiff, panelFileDiffExpectation);
  assert.equal(deviceUiSemanticExpectations.panelOperations, panelOperationsExpectation);
  assert.equal(deviceUiSemanticExpectations.panelMissingSession, panelMissingSessionExpectation);
  assert.equal(deviceUiSemanticExpectations.panelUnreadableAudit, panelUnreadableAuditExpectation);
  assert.equal(deviceUiSemanticExpectations.panelEmptyAudit, panelEmptyAuditExpectation);
  for (const [name, expectation, makeTree] of presetCases) {
    const tree = makeTree();
    const result = assertDeviceUiSemanticTree(tree, expectation);
    const missing = expectation.required.filter(fact => tree.nodes.filter(item => matchesFact(item, fact, tree.nodes)).length !== (fact.count ?? 1));
    assert.deepEqual(result.failures, [], `${name}: ${JSON.stringify(missing)}`);
  }
  // The Operations and Files-preview presets are distinct from the original Files preset, not
  // aliases: the live status must sit under the Operations tabpanel, and the preview must keep its
  // enabled Close preview control and second Files live status.
  const operations = panelTree({ view: 'operations', selection: 'machine' });
  const wrongPanel = clone(operations);
  wrongPanel.nodes.find(item => item.id === 'operations-status').parentId = 'terminal-pane';
  assert.ok(has(assertDeviceUiSemanticTree(wrongPanel, panelOperationsExpectation), 'required-semantic'));
  assert.ok(has(assertDeviceUiSemanticTree(panelTree({ selection: 'machine' }), panelOperationsExpectation), 'required-semantic'));
  const preview = panelTree({ view: 'files-preview', selection: 'machine' });
  const noClose = clone(preview);
  noClose.nodes = noClose.nodes.filter(item => item.id !== 'files-preview-close');
  assert.ok(has(assertDeviceUiSemanticTree(noClose, panelFilesPreviewExpectation), 'required-semantic'));
  assert.ok(has(assertDeviceUiSemanticTree(preview, panelFilesExpectation), 'required-semantic'));
  assert.ok(has(assertDeviceUiSemanticTree(panelTree({ view: 'files', selection: 'machine' }), panelFilesPreviewExpectation), 'required-semantic'));
  // The diff preset is neither a Files alias nor a Preview alias: Close diff, the write-row button
  // and the second Files status must all be present, and no diff text may enter the fixture.
  const diff = panelTree({ view: 'files-diff', selection: 'machine' });
  assert.deepEqual(assertDeviceUiSemanticTree(diff, panelFileDiffExpectation), { failures: [] });
  assert.ok(has(assertDeviceUiSemanticTree(diff, panelFilesExpectation), 'required-semantic'));
  assert.ok(has(assertDeviceUiSemanticTree(diff, panelFilesPreviewExpectation), 'required-semantic'));
  const noDiffButton = clone(diff);
  noDiffButton.nodes = noDiffButton.nodes.filter(item => item.id !== 'file-diff-button');
  assert.ok(has(assertDeviceUiSemanticTree(noDiffButton, panelFileDiffExpectation), 'required-semantic'));
  assert.equal(JSON.stringify(panelFileDiffExpectation).includes('bounded diff'), false);
  assert.equal(JSON.stringify(panelFileDiffExpectation).includes('file content'), false);
});

function matchesFact(item, fact, nodes = []) {
  if (item.role !== fact.role) return false;
  if (fact.parentRole !== undefined || fact.parentName !== undefined) {
    const parent = nodes.find(candidate => candidate.id === item.parentId);
    if (!parent) return false;
    if (fact.parentRole !== undefined && parent.role !== fact.parentRole) return false;
    if (fact.parentName !== undefined && parent.name !== fact.parentName) return false;
  }
  if (fact.name !== undefined && item.name !== fact.name) return false;
  if (fact.namePrefix !== undefined && !item.name.startsWith(fact.namePrefix)) return false;
  if (fact.nameSuffix !== undefined && !item.name.endsWith(fact.nameSuffix)) return false;
  for (const key of ['selected', 'pressed', 'expanded', 'disabled', 'hidden', 'focusable', 'live', 'level']) {
    if (fact[key] !== undefined && item[key] !== fact[key]) return false;
  }
  return true;
}

function factNode(fact, id) {
  let name = fact.name ?? '';
  if (fact.namePrefix !== undefined) name = fact.namePrefix + 'forbidden-middle';
  if (fact.nameSuffix !== undefined) name = (fact.namePrefix === undefined ? 'forbidden-middle' : name) + fact.nameSuffix;
  const state = {};
  for (const key of ['selected', 'pressed', 'expanded', 'disabled', 'hidden', 'focusable', 'live', 'level']) {
    if (fact[key] !== undefined) state[key] = fact[key];
  }
  return node(id, fact.role, name, state);
}

test('every preset required fact is enforced and every forbidden fact is rejected', () => {
  for (const [name, expectation, makeTree] of presetCases) {
    for (const [index, fact] of expectation.required.entries()) {
      const tree = makeTree();
      const removed = new Set(tree.nodes.filter(item => matchesFact(item, fact, tree.nodes)).map(item => item.id));
      for (const item of tree.nodes) {
        if (!removed.has(item.id) && removed.has(item.parentId)) {
          const removedParent = tree.nodes.find(candidate => candidate.id === item.parentId);
          if (removedParent?.parentId === undefined) delete item.parentId;
          else item.parentId = removedParent.parentId;
        }
      }
      tree.nodes = tree.nodes.filter(item => !removed.has(item.id));
      const result = assertDeviceUiSemanticTree(tree, expectation);
      assert.ok(has(result, 'required-semantic'), `${name} required[${index}]`);
      assert.equal(JSON.stringify(result).includes('session-current'), false);
    }
    for (const [index, fact] of expectation.forbidden.entries()) {
      const tree = makeTree();
      tree.nodes.push(factNode(fact, `forbidden-${index}`));
      const result = assertDeviceUiSemanticTree(tree, expectation);
      assert.ok(has(result, 'forbidden-semantic'), `${name} forbidden[${index}]`);
      assert.equal(JSON.stringify(result).includes('forbidden-middle'), false);
    }
  }
});

test('required counts reject duplicates and hidden facts do not satisfy visible expectations', () => {
  const tree = panelTree({ view: 'terminal' });
  tree.nodes.push(node('second-main', 'main', '', {}, null));
  assert.ok(has(assertDeviceUiSemanticTree(tree, panelNormalExpectation), 'required-semantic'));

  const hidden = panelTree({ view: 'browser', selection: 'machine' });
  const terminalPane = hidden.nodes.find(item => item.id === 'terminal-pane');
  terminalPane.hidden = false;
  terminalPane.name = 'Terminal';
  assert.ok(has(assertDeviceUiSemanticTree(hidden, panelBrowserExpectation), 'forbidden-semantic'));
});

test('Terminal, Browser, and Files tab selection is mutually exclusive in every preset', () => {
  for (const [name, expectation, makeTree] of presetCases) {
    const tree = makeTree();
    if (name === 'panelNormalExpectation' || !tree.nodes.some(item => item.role === 'tab')) continue; // shared shell / Work have no Live tab facts
    const selectedName = name === 'panelBrowserExpectation' ? 'Browser'
      : name === 'panelFilesExpectation' || name === 'panelFilesPreviewExpectation' || name === 'panelFileDiffExpectation' ? 'Files'
      : name === 'panelOperationsExpectation' ? 'Operations' : 'Terminal';
    const tabs = tree.nodes.filter(item => item.role === 'tab');
    for (const tab of tabs) tab.selected = tab.name === selectedName;
    assert.deepEqual(assertDeviceUiSemanticTree(tree, expectation).failures, [], name);

    const both = clone(tree);
    both.nodes.find(item => item.role === 'tab' && item.name === 'Terminal').selected = true;
    both.nodes.find(item => item.role === 'tab' && item.name === 'Browser').selected = true;
    assert.ok(has(assertDeviceUiSemanticTree(both, expectation), 'forbidden-semantic'), name);

    const neither = clone(tree);
    for (const tab of neither.nodes.filter(item => item.role === 'tab')) tab.selected = false;
    assert.ok(has(assertDeviceUiSemanticTree(neither, expectation), 'required-semantic'), name);

    const wrongSingle = clone(tree);
    const otherName = selectedName === 'Terminal' ? 'Browser' : 'Terminal';
    wrongSingle.nodes.find(item => item.role === 'tab' && item.name === selectedName).selected = false;
    wrongSingle.nodes.find(item => item.role === 'tab' && item.name === otherName).selected = true;
    assert.ok(has(assertDeviceUiSemanticTree(wrongSingle, expectation), 'required-semantic'), name);

    const unknownInactive = clone(tree);
    unknownInactive.nodes.find(item => item.role === 'tab' && item.name === selectedName).selected = null;
    assert.ok(has(assertDeviceUiSemanticTree(unknownInactive, expectation), 'required-semantic'), name);

    const extraSelectedOption = clone(tree);
    const selected = extraSelectedOption.nodes.find(item => item.role === 'option' && item.selected === true);
    if (selected && expectation.required.some(fact => fact.role === 'option' && fact.selected === true)) {
      extraSelectedOption.nodes.push({ ...selected, id: 'extra-selected-option' });
      assert.ok(has(assertDeviceUiSemanticTree(extraSelectedOption, expectation), 'required-semantic'), name);
    }
  }
});

test('Following live pressed state is required independently of tab selection', () => {
  for (const [name, expectation, makeTree] of presetCases) {
    if (!['panelBrowserExpectation','panelFilesExpectation','panelFilesPreviewExpectation','panelFileDiffExpectation','panelOperationsExpectation'].includes(name)) continue; // follow state is owned by the Live presets
    const tree = makeTree();
    tree.nodes.find(item => item.id === 'follow-current').pressed = false;
    assert.ok(has(assertDeviceUiSemanticTree(tree, expectation), 'required-semantic'), name);
  }
});

test('missing, unreadable, and empty audit states remain semantically distinct', () => {
  assert.ok(has(assertDeviceUiSemanticTree(panelTree({ selection: 'machine', audit: 'empty' }), panelUnreadableAuditExpectation), 'required-semantic'));
  assert.ok(has(assertDeviceUiSemanticTree(panelTree({ selection: 'machine', audit: 'unreadable' }), panelEmptyAuditExpectation), 'required-semantic'));
  assert.deepEqual(assertDeviceUiSemanticTree(panelTree({ selection: 'missing', audit: 'unreadable' }), panelMissingSessionExpectation), { failures: [] });
  assert.ok(has(assertDeviceUiSemanticTree(panelTree({ audit: 'unreadable' }), panelNormalExpectation), 'forbidden-semantic'));
  // A named-but-absent Session suppresses the empty note: neither scope can be claimed, so both
  // emptiness notes are forbidden even alongside an unreadable audit.
  assert.ok(has(assertDeviceUiSemanticTree(panelTree({ selection: 'missing', audit: 'empty' }), panelMissingSessionExpectation), 'forbidden-semantic'));

  const both = panelTree({ selection: 'missing', audit: 'empty' });
  both.nodes.push(node('workspace-unreadable', 'status', "The activity record could not be read. Nothing is shown until it is available.", { live: 'polite' }));
  assert.ok(has(assertDeviceUiSemanticTree(both, panelMissingSessionExpectation), 'forbidden-semantic'));
});

test('SSR-shaped audit paragraphs capture as named live statuses for their presets', () => {
  for (const [audit] of [
    ['unreadable'],
    ['empty'],
  ]) {
    const document = captureFixtureDocument();
    document.elements.find(item => item.getAttribute('role') === 'alert').remove();
    document.getElementById('content').append(element('p', {
      id: `workspace-${audit}`, role: 'status', 'aria-live': 'polite',
    }, text(audit === 'empty' ? 'No call has been recorded on this machine yet.' : "The activity record could not be read. Nothing is shown until it is available.")));
    const tree = serializedCapture(document);
    assert.deepEqual(checkDeviceUiSemanticTree(tree), { failures: [] });
    const note = audit === 'empty' ? 'No call has been recorded on this machine yet.' : "The activity record could not be read. Nothing is shown until it is available.";
    assert.deepEqual(assertDeviceUiSemanticTree(tree, {
      required: [{ role: 'status', name: note, live: 'polite', hidden: false }], forbidden: [],
    }), { failures: [] }, audit);
  }
});

test('accessible-name prefix and suffix matching is bounded and case-sensitive', () => {
  const tree = panelTree({ selection: 'missing' });
  assert.deepEqual(assertDeviceUiSemanticTree(tree, {
    required: [{ role: 'alert', namePrefix: 'Session ', nameSuffix: 'No other Session was substituted.' }],
    forbidden: [],
  }), { failures: [] });
  tree.nodes.find(item => item.role === 'alert').name = 'session missing-current is not in this workspace window. No other Session was substituted.';
  assert.ok(has(assertDeviceUiSemanticTree(tree, panelMissingSessionExpectation), 'required-semantic'));
});

test('assertions reject malformed expectations and invalid trees without throwing or leaking text', () => {
  const secretTree = panelTree();
  secretTree.nodes.find(item => item.id === 'current-option').name = 'sensitive-payload';
  secretTree.nodes.find(item => item.id === 'current-option').selected = 'yes';
  const invalidResult = assertDeviceUiSemanticTree(secretTree, panelNormalExpectation);
  assert.ok(invalidResult.failures.length > 0);
  assert.equal(JSON.stringify(invalidResult).includes('sensitive-payload'), false);

  for (const expectation of [
    null,
    {},
    { required: [], forbidden: 'no' },
    { required: [{ role: 'not-a-role', name: 'x' }], forbidden: [] },
    { required: [{ role: 'button', name: 'x', selector: '#x' }], forbidden: [] },
    { required: [{ role: 'button', name: 'x'.repeat(161) }], forbidden: [] },
    { required: [{ role: 'button', name: 'x', count: 0 }], forbidden: [] },
    { required: [{ role: 'button', name: 'x', hidden: 'false' }], forbidden: [] },
    { required: [], forbidden: [{ role: 'button', name: 'x', count: 1 }] },
    { required: [], forbidden: [], exclusiveGroups: 'no' },
    { required: [], forbidden: [], exclusiveGroups: [[{ role: 'status', name: 'x', count: 1 }]] },
    { required: [], forbidden: [], exclusiveGroups: [[{ role: 'status', name: 'x' }, { name: 'x', role: 'status' }]] },
    { required: [], forbidden: [], exclusiveGroups: [[{ role: 'status', name: 'x' }, { role: 'status', name: 'x', selected: undefined }]] },
    { required: [], forbidden: [], exclusiveGroups: [[]] },
  ]) {
    const result = assertDeviceUiSemanticTree(panelTree(), expectation);
    assert.ok(has(result, 'expectation'));
    assert.equal(JSON.stringify(result).includes('sensitive-payload'), false);
  }
});

test('exclusive groups reject canonical duplicate facts instead of failing one matching node twice', () => {
  const tree = panelTree();
  const fact = { role: 'status', name: 'Live', live: 'polite', hidden: false };
  const result = assertDeviceUiSemanticTree(tree, {
    required: [], forbidden: [], exclusiveGroups: [[fact, { hidden: false, live: 'polite', name: 'Live', role: 'status' }]],
  });
  assert.ok(has(result, 'expectation'));
  assert.equal(has(result, 'exclusive-semantic'), false);
});

test('presets contain only semantic facts, never selectors, ids, payload text, or sensitive keys', () => {
  const allowed = new Set(['role', 'name', 'namePrefix', 'nameSuffix', 'parentRole', 'parentName', 'selected', 'pressed', 'expanded', 'disabled', 'hidden', 'focusable', 'live', 'level', 'count']);
  for (const [, expectation] of presetCases) {
    const facts = [...expectation.required, ...expectation.forbidden, ...(expectation.exclusiveGroups || []).flat()];
    for (const fact of facts) {
      for (const key of Object.keys(fact)) assert.ok(allowed.has(key), key);
      assert.equal(typeof fact.role, 'string');
    }
  }
  const serialized = JSON.stringify(deviceUiSemanticExpectations);
  for (const payload of ['session-current', 'missing-current', 'txn-fixture', 'https://', 'command=', '/tmp/']) {
    assert.equal(serialized.includes(payload), false, payload);
  }
  for (const key of ['value', 'textContent', 'href', 'query', 'token', 'terminal', 'selector', 'id', 'parentId']) {
    assert.equal(serialized.includes(`"${key}"`), false, key);
  }
});

test('capture and validator keep byte-identical sensitive predicates', () => {
  // The capture body is serialized with toString(), so it cannot reference module scope and must
  // carry its own copy of both predicates. Drift between the copies would let the browser refuse a
  // tree the validator accepts, or the reverse. Nothing else proves they stay identical.
  const source = readFileSync(new URL('./device-ui-semantic.mjs', import.meta.url), 'utf8');
  const literal = name => {
    const match = new RegExp(`^\\s*(?:const|let)\\s+${name}\\s*=\\s*(/.*/[a-z]*);\\s*$`, 'm').exec(source);
    assert.ok(match, `${name} literal not found`);
    return match[1];
  };
  assert.equal(literal('sensitiveCamelPattern'), literal('SENSITIVE_CAMEL_PATTERN'));
  assert.equal(literal('sensitiveTextPattern'), literal('SENSITIVE_TEXT_PATTERN'));
});
