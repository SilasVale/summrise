/**
 * Privacy-bounded SemanticTreeV1 capture and Node-side acceptance policy.
 *
 * The browser driver serializes captureDeviceUiSemanticTree.toString(). Every browser helper,
 * limit, and vocabulary used by that function therefore lives inside its body. The capture reads
 * semantic attributes and bounded label/status text only: never input values, hrefs, URL queries,
 * terminal/pre/canvas contents, arbitrary page text, or environment.
 */

const MAX_NODES = 2000;
const MAX_ID_LENGTH = 160;
const MAX_NAME_LENGTH = 160;
const MAX_PATH_LENGTH = 512;
const MAX_HASH_LENGTH = 128;
const LIVE_VALUES = new Set(['off', 'polite', 'assertive']);
const ROLE_VALUES = new Set([
  'alert', 'alertdialog', 'application', 'article', 'banner', 'blockquote', 'button', 'caption',
  'cell', 'checkbox', 'code', 'columnheader', 'combobox', 'complementary', 'contentinfo',
  'definition', 'deletion', 'dialog', 'directory', 'document', 'emphasis', 'feed', 'figure',
  'form', 'generic', 'grid', 'gridcell', 'group', 'heading', 'img', 'insertion', 'link', 'list',
  'listbox', 'listitem', 'log', 'main', 'marquee', 'math', 'menu', 'menubar', 'menuitem',
  'menuitemcheckbox', 'menuitemradio', 'meter', 'navigation', 'none', 'note', 'option',
  'paragraph', 'presentation', 'progressbar', 'radio', 'radiogroup', 'region', 'row', 'rowgroup',
  'rowheader', 'scrollbar', 'search', 'searchbox', 'section', 'sectionhead', 'select', 'separator',
  'slider', 'spinbutton', 'status', 'strong', 'structure', 'subscript', 'superscript', 'switch',
  'tab', 'table', 'tablist', 'tabpanel', 'term', 'textbox', 'timer', 'toolbar', 'tooltip', 'tree',
  'treegrid', 'treeitem', 'widget', 'window',
]);
const FORBIDDEN_KEYS = new Set(['value', 'textcontent', 'href', 'query', 'token', 'terminal']);
const TREE_KEYS = ['schemaVersion', 'route', 'viewport', 'focus', 'nodes'];
const VIEWPORT_KEYS = ['width', 'height'];
const FOCUS_KEYS = ['id', 'role', 'name'];
const NODE_REQUIRED_KEYS = [
  'id', 'role', 'name', 'selected', 'pressed', 'expanded', 'disabled', 'hidden', 'focusable', 'live', 'level',
];
const FACT_KEYS = new Set([
  'role', 'name', 'namePrefix', 'nameSuffix', 'parentRole', 'parentName', 'selected', 'pressed',
  'expanded', 'disabled', 'hidden', 'focusable', 'live', 'level', 'count',
]);
const SENSITIVE_TEXT_PATTERN = /(?:[?&][a-z0-9_.~-]+=|(?:^|[\s_])(?:session|command|args|path|url|key|code|auth|username|user|passwd|pwd|credential|credentials|token|secret|password|authorization|access[_-]?token|api[_-]?key|client[_-]?secret)\s*[:=]|\b(?:token|secret|password|authorization|credential|credentials)\b|\b[a-z0-9]+(?:[_-][a-z0-9]+)*[_-](?:token|secret|password|authorization|credential|credentials)(?:[_-][a-z0-9]+)*\b|\b(?:token|secret|password|authorization|credential|credentials)(?:[_-][a-z0-9]+)+\b|\b(?:access|refresh|id|session|client)[_-]?(?:token|secret|password|authorization|credential)s?\b|\bapi[_-]?key\b|\b(?:private|access)[_-]?key(?:[_-]?id)?\b|\baws[_-]?access[_-]?key(?:[_-]?id)?\b|\bbearer\s+\S+)/i;
// A camelCase Key is a credential only when a sensitive stem precedes it, so HotKey/TurnKey/KeyValue
// stay benign. captureDeviceUiSemanticTree is serialized into the browser and carries a copy of this
// pattern; the two must stay identical.
const SENSITIVE_CAMEL_PATTERN = /\b[A-Za-z0-9]+(?:Token|Secret|Password|Authorization|Credential)s?(?:[A-Z][A-Za-z0-9]*)?\b|\b(?:[Tt]oken|[Ss]ecret|[Pp]assword|[Aa]uthorization|[Cc]redential)s?[A-Z][A-Za-z0-9]*\b|\b[A-Za-z0-9]*(?:[Pp]rivate|[Aa]ccess|[Aa]pi|[Aa]ws|[Aa]uth|[Aa]ccount|[Ss]igning|[Ee]ncryption|[Ss]ession|[Ss]ecret|[Tt]oken|[Pp]assword|[Aa]uthorization|[Cc]redential)Keys?(?:[A-Z][A-Za-z0-9]*)?\b/;
const sensitiveText = value => typeof value === 'string'
  && (SENSITIVE_TEXT_PATTERN.test(value) || SENSITIVE_CAMEL_PATTERN.test(value));

export function captureDeviceUiSemanticTree() {
  try {
    const maxNodes = 2000;
    const maxIdLength = 160;
    const maxNameLength = 160;
    const maxPathLength = 512;
    const maxHashLength = 128;
    const liveValues = new Set(['off', 'polite', 'assertive']);
    const roleValues = new Set([
      'alert', 'alertdialog', 'application', 'article', 'banner', 'blockquote', 'button', 'caption',
      'cell', 'checkbox', 'code', 'columnheader', 'combobox', 'complementary', 'contentinfo',
      'definition', 'deletion', 'dialog', 'directory', 'document', 'emphasis', 'feed', 'figure',
      'form', 'generic', 'grid', 'gridcell', 'group', 'heading', 'img', 'insertion', 'link', 'list',
      'listbox', 'listitem', 'log', 'main', 'marquee', 'math', 'menu', 'menubar', 'menuitem',
      'menuitemcheckbox', 'menuitemradio', 'meter', 'navigation', 'none', 'note', 'option',
      'paragraph', 'presentation', 'progressbar', 'radio', 'radiogroup', 'region', 'row', 'rowgroup',
      'rowheader', 'scrollbar', 'search', 'searchbox', 'section', 'sectionhead', 'select', 'separator',
      'slider', 'spinbutton', 'status', 'strong', 'structure', 'subscript', 'superscript', 'switch',
      'tab', 'table', 'tablist', 'tabpanel', 'term', 'textbox', 'timer', 'toolbar', 'tooltip', 'tree',
      'treegrid', 'treeitem', 'widget', 'window',
    ]);
    const contentRoles = new Set([
      'button', 'heading', 'link', 'status', 'alert', 'option', 'menuitem', 'menuitemcheckbox',
      'menuitemradio', 'tab', 'treeitem', 'checkbox', 'radio', 'switch', 'slider', 'spinbutton',
    ]);
    const excludedTags = new Set(['script', 'style', 'noscript', 'template', 'pre', 'canvas', 'terminal', 'xterm']);
    const inputRoles = {
      button: 'button', submit: 'button', reset: 'button', checkbox: 'checkbox', radio: 'radio',
      range: 'slider', number: 'spinbutton', search: 'searchbox', text: 'textbox', email: 'textbox',
      tel: 'textbox', url: 'textbox', password: 'textbox', hidden: 'none',
    };
    const nativeRoles = {
      main: 'main', nav: 'navigation', aside: 'complementary', header: 'banner', footer: 'contentinfo',
      form: 'form', h1: 'heading', h2: 'heading', h3: 'heading', h4: 'heading', h5: 'heading', h6: 'heading',
      button: 'button', a: 'link', select: 'combobox', option: 'option', textarea: 'textbox',
      summary: 'button', details: 'group', img: 'img', ul: 'list', ol: 'list', li: 'listitem',
      table: 'table', thead: 'rowgroup', tbody: 'rowgroup', tfoot: 'rowgroup', tr: 'row', td: 'cell',
      th: 'columnheader', blockquote: 'blockquote', code: 'code', em: 'emphasis', strong: 'strong',
      del: 'deletion', ins: 'insertion', sub: 'subscript', sup: 'superscript', p: 'paragraph',
      article: 'article', figure: 'figure', figcaption: 'caption', meter: 'meter', progress: 'progressbar',
    };
    const namedNativeRegions = new Set(['section', 'form']);
    const voidTags = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr']);
    const nodes = [];
    const byElement = new Map();
    const usedIds = new Set();
    const fallbackOrdinals = new Map();
    let visited = 0;

    const clean = value => String(value ?? '').replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ').replace(/\s+/g, ' ').trim();
    const cap = (value, limit) => value.length <= limit ? value : value.slice(0, limit - 1) + '…';
    const sensitiveTextPattern = /(?:[?&][a-z0-9_.~-]+=|(?:^|[\s_])(?:session|command|args|path|url|key|code|auth|username|user|passwd|pwd|credential|credentials|token|secret|password|authorization|access[_-]?token|api[_-]?key|client[_-]?secret)\s*[:=]|\b(?:token|secret|password|authorization|credential|credentials)\b|\b[a-z0-9]+(?:[_-][a-z0-9]+)*[_-](?:token|secret|password|authorization|credential|credentials)(?:[_-][a-z0-9]+)*\b|\b(?:token|secret|password|authorization|credential|credentials)(?:[_-][a-z0-9]+)+\b|\b(?:access|refresh|id|session|client)[_-]?(?:token|secret|password|authorization|credential)s?\b|\bapi[_-]?key\b|\b(?:private|access)[_-]?key(?:[_-]?id)?\b|\baws[_-]?access[_-]?key(?:[_-]?id)?\b|\bbearer\s+\S+)/i;
    const sensitiveCamelPattern = /\b[A-Za-z0-9]+(?:Token|Secret|Password|Authorization|Credential)s?(?:[A-Z][A-Za-z0-9]*)?\b|\b(?:[Tt]oken|[Ss]ecret|[Pp]assword|[Aa]uthorization|[Cc]redential)s?[A-Z][A-Za-z0-9]*\b|\b[A-Za-z0-9]*(?:[Pp]rivate|[Aa]ccess|[Aa]pi|[Aa]ws|[Aa]uth|[Aa]ccount|[Ss]igning|[Ee]ncryption|[Ss]ession|[Ss]ecret|[Tt]oken|[Pp]assword|[Aa]uthorization|[Cc]redential)Keys?(?:[A-Z][A-Za-z0-9]*)?\b/;
    const sensitiveText = value => sensitiveTextPattern.test(value) || sensitiveCamelPattern.test(value);
    const safeText = value => {
      const text = cap(clean(value), maxNameLength);
      if (sensitiveText(text)) throw new Error('privacy-bearing semantic text');
      return text;
    };
    const attr = (element, name) => element.getAttribute(name);
    const tag = element => element.localName.toLowerCase();
    const computed = element => getComputedStyle(element);
    const isExcludedSubtree = element => {
      if (excludedTags.has(tag(element)) || element.classList?.contains('xterm')) return true;
      if (attr(element, 'role')?.trim().toLowerCase() === 'terminal') return true;
      return false;
    };
    const hidden = element => {
      for (let current = element; current && current.nodeType === 1; current = current.parentElement) {
        if (current.hasAttribute('hidden') || current.hasAttribute('inert')) return true;
        if ((attr(current, 'aria-hidden') || '').trim().toLowerCase() === 'true') return true;
        const style = computed(current);
        if (style.display === 'none' || ['hidden', 'collapse'].includes(style.visibility)
          || style.contentVisibility === 'hidden') return true;
        if (tag(current) === 'details' && !current.open) {
          const summary = [...current.children].find(child => tag(child) === 'summary');
          if (element !== current && (!summary || (element !== summary && !summary.contains(element)))) return true;
        }
      }
      return false;
    };
    const textFrom = (root, allowContent) => {
      if (!root) return '';
      if (root.nodeType === 3) return safeText(root.data || '');
      if (root.nodeType !== 1 || isExcludedSubtree(root) || hidden(root)) return '';
      if (tag(root) === 'input' || tag(root) === 'textarea') return '';
      if (!allowContent && !contentRoles.has(roleOf(root))) return '';
      const parts = [];
      const walk = node => {
        if (parts.join(' ').length > maxNameLength * 2) return;
        if (node.nodeType === 3) { parts.push(safeText(node.data)); return; }
        if (node.nodeType !== 1 || isExcludedSubtree(node) || hidden(node)) return;
        if (tag(node) === 'input' || tag(node) === 'textarea') return;
        if (tag(node) === 'img') {
          const alt = safeText(attr(node, 'alt'));
          if (alt) parts.push(alt);
        }
        for (const child of node.childNodes) walk(child);
      };
      walk(root);
      return safeText(parts.join(' '));
    };
    const explicitRole = element => {
      const value = attr(element, 'role');
      if (value === null || value.trim() === '') return null;
      const roles = value.trim().toLowerCase().split(/\s+/);
      const role = roles.find(candidate => roleValues.has(candidate));
      if (!role) throw new Error('invalid semantic role');
      return role;
    };
    const roleOf = element => {
      const explicit = explicitRole(element);
      if (explicit) return explicit;
      const elementTag = tag(element);
      if (elementTag === 'input') return inputRoles[(attr(element, 'type') || 'text').trim().toLowerCase()] || 'textbox';
      if (elementTag === 'a') return element.hasAttribute('href') ? 'link' : null;
      if (elementTag === 'section') {
        return attr(element, 'aria-label')?.trim() || attr(element, 'aria-labelledby')?.trim() ? 'region' : null;
      }
      if (namedNativeRegions.has(elementTag)) {
        return attr(element, 'aria-label')?.trim() || attr(element, 'aria-labelledby')?.trim() ? nativeRoles[elementTag] : null;
      }
      return nativeRoles[elementTag] || null;
    };
    const booleanAttr = (element, name) => {
      const value = attr(element, name);
      if (value === null) return null;
      const normalized = value.trim().toLowerCase();
      if (normalized === 'true') return true;
      if (normalized === 'false') return false;
      throw new Error('invalid semantic boolean');
    };
    const accessibleName = element => {
      if (tag(element) === 'option' && element.closest('#browser-targets')) return '';
      const labelledBy = clean(attr(element, 'aria-labelledby'));
      if (labelledBy) {
        const names = labelledBy.split(/\s+/).map(id => document.getElementById(id)).filter(Boolean)
          .map(label => textFrom(label, true));
        const name = safeText(names.filter(Boolean).join(' '));
        if (name) return name;
      }
      const ariaLabel = safeText(attr(element, 'aria-label'));
      if (ariaLabel) return ariaLabel;
      if (tag(element) === 'img') {
        const alt = safeText(attr(element, 'alt'));
        if (alt) return alt;
      }
      if (['input', 'select', 'textarea'].includes(tag(element))) {
        const labels = [...(element.labels || [])];
        const name = safeText(labels.map(label => textFrom(label, true)).filter(Boolean).join(' '));
        if (name) return name;
      }
      return textFrom(element, contentRoles.has(roleOf(element)));
    };
    const stableId = (element, role, name) => {
      for (const attribute of ['data-semantic-id', 'id']) {
        const value = clean(attr(element, attribute));
        if (!value) continue;
        if (sensitiveText(value)) throw new Error('privacy-bearing semantic id');
        if (value.length > maxIdLength || !/^[a-z][a-z0-9_.:-]*$/i.test(value)) throw new Error('invalid semantic id');
        if (usedIds.has(value)) throw new Error('duplicate semantic id');
        usedIds.add(value);
        return value;
      }
      const key = `${role}\u0000${name}`;
      const next = (fallbackOrdinals.get(key) || 0) + 1;
      fallbackOrdinals.set(key, next);
      let hash = 2166136261;
      const identity = `${role}\u0000${name}\u0000${next}`;
      for (let index = 0; index < identity.length; index++) {
        hash ^= identity.charCodeAt(index);
        hash = Math.imul(hash, 16777619);
      }
      const value = `semantic-${role}-${(hash >>> 0).toString(36)}-${next}`;
      if (sensitiveText(value)) throw new Error('privacy-bearing fallback id');
      if (usedIds.has(value)) throw new Error('duplicate fallback id');
      usedIds.add(value);
      return value;
    };
    const captureNode = (element, parentId) => {
      const role = roleOf(element);
      if (!role || role === 'none' || role === 'presentation') return null;
      const isHidden = hidden(element);
      const name = isHidden ? '' : accessibleName(element);
      const id = stableId(element, role, name);
      let selected = booleanAttr(element, 'aria-selected');
      if (selected === null && tag(element) === 'option') selected = !!element.selected;
      const pressed = booleanAttr(element, 'aria-pressed');
      let expanded = booleanAttr(element, 'aria-expanded');
      if (expanded === null && tag(element) === 'details') expanded = !!element.open;
      if (expanded === null && tag(element) === 'summary') {
        const details = element.parentElement;
        if (details && tag(details) === 'details') expanded = !!details.open;
      }
      const ariaDisabled = booleanAttr(element, 'aria-disabled');
      const disabled = !!element.disabled || ariaDisabled === true;
      let live = attr(element, 'aria-live');
      if (live !== null) {
        live = live.trim().toLowerCase();
        if (!liveValues.has(live)) throw new Error('invalid semantic live region');
      } else live = role === 'alert' ? 'assertive' : role === 'status' ? 'polite' : null;
      let level = null;
      if (role === 'heading') {
        const headingLevel = /^h([1-6])$/.exec(tag(element));
        const ariaLevel = attr(element, 'aria-level');
        if (ariaLevel !== null) {
          if (!/^[1-6]$/.test(ariaLevel.trim())) throw new Error('invalid semantic level');
          level = Number(ariaLevel.trim());
        } else if (headingLevel) level = Number(headingLevel[1]);
      }
      const focusable = !disabled && !isHidden && !element.closest('[inert],[aria-hidden="true"]')
        && (element.tabIndex >= 0 || element.isContentEditable === true);
      const result = {
        id, ...(parentId === null ? {} : { parentId }), role, name,
        selected: selected ?? null, pressed: pressed ?? null, expanded: expanded ?? null, disabled, hidden: isHidden,
        focusable, live, level,
      };
      nodes.push(result);
      byElement.set(element, result);
      return result;
    };
    const visit = (element, parentId, inheritedHidden, inheritedExcluded) => {
      if (!element || element.nodeType !== 1 || ++visited > 100000) throw new Error('semantic tree too large');
      const excluded = inheritedExcluded || isExcludedSubtree(element);
      const isHidden = inheritedHidden || hidden(element);
      let nextParentId = parentId;
      if (!excluded) {
        const captured = captureNode(element, parentId);
        if (captured) nextParentId = captured.id;
      }
      if (excluded || voidTags.has(tag(element))) return;
      for (const child of element.children) visit(child, nextParentId, isHidden, excluded);
    };

    if (!document || !document.body || typeof getComputedStyle !== 'function') throw new Error('missing DOM');
    const pathname = clean(location.pathname);
    if (sensitiveText(pathname)) throw new Error('privacy-bearing route path');
    if (!pathname.startsWith('/') || pathname.length > maxPathLength || /[?#]/.test(pathname)) throw new Error('invalid route');
    const hash = clean(location.hash);
    if (sensitiveText(hash)) throw new Error('privacy-bearing route hash');
    if (hash && (!hash.startsWith('#') || hash.length > maxHashLength || !/^#[a-z0-9_.:-]+$/i.test(hash))) throw new Error('invalid route hash');
    const width = Number(innerWidth);
    const height = Number(innerHeight);
    if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0 || width > 100000 || height > 100000) throw new Error('invalid viewport');
    visit(document.body, null, false, false);
    if (nodes.length > maxNodes) throw new Error('too many semantic nodes');
    const active = document.activeElement;
    const focused = active && byElement.get(active);
    return {
      schemaVersion: 1,
      route: { path: pathname, ...(hash ? { hash } : {}) },
      viewport: { width, height },
      focus: focused ? { id: focused.id, role: focused.role, name: focused.name } : null,
      nodes,
    };
  } catch {
    return { schemaVersion: 1, captureError: 'semantic-capture-failed' };
  }
}

const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
const positiveInteger = value => Number.isInteger(value) && value > 0;
const boolean = value => typeof value === 'boolean';
const nullableBoolean = value => value === null || boolean(value);
const bounded = (value, limit, { nonempty = false } = {}) => typeof value === 'string'
  && value.length >= (nonempty ? 1 : 0) && value.length <= limit
  && !/[\u0000-\u001f\u007f-\u009f]/.test(value);
const validId = value => bounded(value, MAX_ID_LENGTH, { nonempty: true }) && /^[a-z][a-z0-9_.:-]*$/i.test(value);
const validRole = value => typeof value === 'string' && ROLE_VALUES.has(value);
const validLive = value => value === null || LIVE_VALUES.has(value);
const validLevel = value => value === null || Number.isInteger(value) && value >= 1 && value <= 6;
const exactKeys = (value, required, optional = []) => {
  if (!object(value)) return false;
  const keys = Object.keys(value);
  const allowed = new Set([...required, ...optional]);
  return required.every(key => Object.hasOwn(value, key)) && keys.every(key => allowed.has(key));
};
const routeValid = route => exactKeys(route, ['path'], ['hash'])
  && bounded(route.path, MAX_PATH_LENGTH, { nonempty: true }) && route.path.startsWith('/') && !/[?#]/.test(route.path)
  && (route.hash === undefined || bounded(route.hash, MAX_HASH_LENGTH, { nonempty: true })
    && /^#[a-z0-9_.:-]+$/i.test(route.hash));
const viewportValid = viewport => exactKeys(viewport, VIEWPORT_KEYS)
  && VIEWPORT_KEYS.every(key => positiveInteger(viewport[key]) && viewport[key] <= 100000);
const focusValid = focus => focus === null || exactKeys(focus, FOCUS_KEYS)
  && validId(focus.id) && validRole(focus.role) && bounded(focus.name, MAX_NAME_LENGTH);
const nodeValid = item => exactKeys(item, NODE_REQUIRED_KEYS, ['parentId'])
  && validId(item.id) && (item.parentId === undefined || validId(item.parentId))
  && validRole(item.role) && bounded(item.name, MAX_NAME_LENGTH)
  && nullableBoolean(item.selected) && nullableBoolean(item.pressed) && nullableBoolean(item.expanded)
  && boolean(item.disabled) && boolean(item.hidden) && boolean(item.focusable)
  && validLive(item.live) && validLevel(item.level);

function sensitiveFieldPresent(value) {
  const seen = new Set();
  const stack = [value];
  while (stack.length) {
    const current = stack.pop();
    if (current === null || typeof current !== 'object' || seen.has(current)) continue;
    seen.add(current);
    for (const key of Object.keys(current)) {
      if (FORBIDDEN_KEYS.has(key.toLowerCase())) return true;
      stack.push(current[key]);
    }
    if (Array.isArray(current)) for (const item of current) stack.push(item);
  }
  return false;
}

function sensitiveSemanticTextPresent(tree) {
  if (tree.route && (sensitiveText(tree.route.path) || sensitiveText(tree.route.hash))) return true;
  if (tree.focus && (sensitiveText(tree.focus.id) || sensitiveText(tree.focus.name))) return true;
  return Array.isArray(tree.nodes) && tree.nodes.some(item => item
    && (sensitiveText(item.id) || sensitiveText(item.name)));
}

/** Validate an artifact without ever including supplied values in diagnostics. */
export function checkDeviceUiSemanticTree(tree) {
  const failures = [];
  const fail = (check, detail) => failures.push({ check, detail });
  try {
    if (!object(tree)) { fail('schema', 'Semantic tree must be an object'); return { failures }; }
    if (sensitiveFieldPresent(tree)) fail('sensitive-field', 'Privacy-sensitive field is forbidden');
    if (sensitiveSemanticTextPresent(tree)) fail('sensitive-text', 'Privacy-sensitive semantic text is forbidden');
    if (Object.hasOwn(tree, 'captureError')) {
      if (exactKeys(tree, ['schemaVersion', 'captureError']) && tree.schemaVersion === 1
        && tree.captureError === 'semantic-capture-failed') fail('capture-error', 'Semantic capture failed closed');
      else fail('schema', 'Capture error must use the exact SemanticTreeV1 error shape');
      return { failures };
    }
    if (!exactKeys(tree, TREE_KEYS) || tree.schemaVersion !== 1) {
      fail('schema', 'Semantic tree does not match SemanticTreeV1');
      return { failures };
    }
    let schemaValid = routeValid(tree.route) && viewportValid(tree.viewport) && focusValid(tree.focus)
      && Array.isArray(tree.nodes) && tree.nodes.length > 0 && tree.nodes.length <= MAX_NODES;
    if (!schemaValid) fail('schema', 'Semantic tree contains malformed or unbounded facts');
    const ids = new Map();
    for (const item of tree.nodes || []) {
      if (!nodeValid(item)) { schemaValid = false; fail('node-schema', 'Semantic node does not match SemanticTreeV1'); continue; }
      if (ids.has(item.id)) fail('duplicate-id', 'Semantic node ids must be unique');
      else ids.set(item.id, item);
    }
    if (!schemaValid) return { failures };
    for (const item of tree.nodes) {
      if (item.parentId !== undefined && !ids.has(item.parentId)) fail('parent-reference', 'Semantic parent id does not resolve');
    }
    const complete = new Set();
    for (const item of tree.nodes) {
      if (complete.has(item.id)) continue;
      const path = new Set();
      let current = item;
      let cyclic = false;
      while (current.parentId !== undefined) {
        if (path.has(current.id) || current.parentId === current.id) { cyclic = true; break; }
        if (complete.has(current.id)) break;
        path.add(current.id);
        const parent = ids.get(current.parentId);
        if (!parent) break;
        current = parent;
      }
      if (cyclic) fail('parent-cycle', 'Semantic parent references must be acyclic');
      else for (const id of path) complete.add(id);
    }
    if (tree.focus !== null) {
      const focused = ids.get(tree.focus.id);
      if (!focused || focused.role !== tree.focus.role || focused.name !== tree.focus.name) {
        fail('focus-reference', 'Focused semantic node does not resolve with matching role and name');
      }
    }
  } catch {
    fail('schema', 'Semantic tree could not be validated safely');
  }
  return { failures };
}

function expectationValid(expectation) {
  if (!exactKeys(expectation, ['required', 'forbidden'], ['exclusiveGroups']) || !Array.isArray(expectation.required)
    || !Array.isArray(expectation.forbidden) || expectation.required.length > MAX_NODES
    || expectation.forbidden.length > MAX_NODES) return false;
  if (expectation.exclusiveGroups !== undefined && (!Array.isArray(expectation.exclusiveGroups)
    || expectation.exclusiveGroups.length > MAX_NODES)) return false;
  const factValid = fact => {
    if (!object(fact) || !Object.keys(fact).every(key => FACT_KEYS.has(key)) || !validRole(fact.role)) return false;
    if (fact.name !== undefined && !bounded(fact.name, MAX_NAME_LENGTH)) return false;
    if (fact.namePrefix !== undefined && !bounded(fact.namePrefix, MAX_NAME_LENGTH)) return false;
    if (fact.nameSuffix !== undefined && !bounded(fact.nameSuffix, MAX_NAME_LENGTH)) return false;
    if (fact.parentRole !== undefined && !validRole(fact.parentRole)) return false;
    if (fact.parentName !== undefined && !bounded(fact.parentName, MAX_NAME_LENGTH)) return false;
    if ((fact.selected !== undefined && !nullableBoolean(fact.selected))
      || (fact.pressed !== undefined && !nullableBoolean(fact.pressed))
      || (fact.expanded !== undefined && !nullableBoolean(fact.expanded))
      || (fact.disabled !== undefined && !boolean(fact.disabled))
      || (fact.hidden !== undefined && !boolean(fact.hidden))
      || (fact.focusable !== undefined && !boolean(fact.focusable))) return false;
    return (fact.live === undefined || validLive(fact.live)) && (fact.level === undefined || validLevel(fact.level));
  };
  const groupValid = group => {
    if (!Array.isArray(group) || group.length < 2 || group.length > MAX_NODES
      || !group.every(fact => factValid(fact) && fact.count === undefined)) return false;
    const canonical = new Set(group.map(fact => JSON.stringify(Object.keys(fact)
      .filter(key => fact[key] !== undefined).sort().map(key => [key, fact[key]]))));
    return canonical.size === group.length;
  };
  return expectation.required.every(fact => factValid(fact)
    && (fact.count === undefined || positiveInteger(fact.count) && fact.count <= MAX_NODES))
    && expectation.forbidden.every(fact => factValid(fact) && fact.count === undefined)
    && (expectation.exclusiveGroups || []).every(groupValid);
}

function matchesFact(item, fact, byId) {
  if (item.role !== fact.role) return false;
  if (fact.parentRole !== undefined || fact.parentName !== undefined) {
    const parent = byId.get(item.parentId);
    if (!parent || fact.parentRole !== undefined && parent.role !== fact.parentRole
      || fact.parentName !== undefined && parent.name !== fact.parentName) return false;
  }
  if (fact.name !== undefined && item.name !== fact.name) return false;
  if (fact.namePrefix !== undefined && !item.name.startsWith(fact.namePrefix)) return false;
  if (fact.nameSuffix !== undefined && !item.name.endsWith(fact.nameSuffix)) return false;
  for (const key of ['selected', 'pressed', 'expanded', 'disabled', 'hidden', 'focusable', 'live', 'level']) {
    if (fact[key] !== undefined && item[key] !== fact[key]) return false;
  }
  return true;
}

/** Apply role/name/state expectations to an already valid tree. Diagnostics never echo tree text. */
export function assertDeviceUiSemanticTree(tree, expectation) {
  const validated = checkDeviceUiSemanticTree(tree);
  if (validated.failures.length) return validated;
  if (!expectationValid(expectation)) {
    return { failures: [{ check: 'expectation', detail: 'Semantic expectation is malformed or unbounded' }] };
  }
  const failures = [];
  const byId = new Map(tree.nodes.map(item => [item.id, item]));
  for (const fact of expectation.required) {
    const count = tree.nodes.filter(item => matchesFact(item, fact, byId)).length;
    if (count !== (fact.count ?? 1)) failures.push({ check: 'required-semantic', detail: 'Required semantic fact is missing or duplicated' });
  }
  for (const fact of expectation.forbidden) {
    if (tree.nodes.some(item => matchesFact(item, fact, byId))) failures.push({ check: 'forbidden-semantic', detail: 'Forbidden semantic fact is present' });
  }
  for (const group of expectation.exclusiveGroups || []) {
    const present = group.filter(fact => tree.nodes.some(item => matchesFact(item, fact, byId))).length;
    if (present > 1) failures.push({ check: 'exclusive-semantic', detail: 'Mutually exclusive semantic facts are both present' });
  }
  return { failures };
}

const visible = { hidden: false };
const terminalSelected = { selected: true, ...visible };
const browserSelected = { selected: true, ...visible };
const filesSelected = { selected: true, ...visible };
const operationsSelected = { selected: true, ...visible };
const oneSelectedSessionOption = {
  role: 'option', parentRole: 'combobox', parentName: 'Activity filter', selected: true, ...visible, count: 1,
};
const machineSelected = { role: 'option', name: 'Unattributed work', selected: true, ...visible };
const auditNotes = Object.freeze({
  // Approved E3 copy (panel_workspace.rs:296), with a "Retry" action appended to the accessible
  // name; see review-m0-t6-panel-parity.md §1. Both presets below use a bounded name prefix so the
  // action suffix does not fail an otherwise correct empty state.
  unreadable: "The activity record could not be read. Nothing is shown until it is available.",
  // Approved E1 copy (M0-T6 / review round36-release/review-m0-t6-panel-parity.md §1): the panel
  // empty state says "on this machine yet". This preset scores the rendered panel, so it must track
  // the shipped copy; the old "on this device" wording is gone from panel.rs.
  deviceEmpty: 'No call has been recorded on this machine yet.',
  // Approved E5 copy (panel_workspace.rs:302): a named Session with no rows is a filter result.
  sessionEmpty: 'No steps match these filters.',
});

// Facts present on every flat-IA view: the two real device routes, the four workspace views, the
// identity card, the one main landmark and the one page heading. These replace the old two-level
// panel's sidebar facts without dropping any assertion category.
// The sidebar and its route links are intentionally hidden on phone widths; the a11y nav check and
// the mobile-disclosure interaction assert those facts at the width where they exist. This shared
// set keeps only facts the flat panel exposes on every viewport — except the two desktop-only facts
// below (`contentinfo` and the footer `Machine details` link): the approved phone layout hides
// `.statusbar` (task-506 / cfdac2b6), so `semanticExpectationForCase` drops exactly those two at
// <=700px and still asserts them at desktop widths.
const commonRequired = [
  { role: 'main', count: 1, ...visible },
  { role: 'heading', level: 1, count: 1, ...visible },
  { role: 'contentinfo', count: 1, ...visible },
  { role: 'link', name: 'Machine details', ...visible },
];
const commonForbidden = [
  { role: 'alert', namePrefix: 'Session ', ...visible },
  { role: 'status', name: auditNotes.unreadable, ...visible },
  { role: 'status', name: auditNotes.deviceEmpty, ...visible },
  { role: 'status', name: auditNotes.sessionEmpty, ...visible },
];

// The Live view keeps one full-width tool at a time; every tab is keyboard reachable, and exactly
// one tab is selected. Operations/Files/Browser panes must never leak into another tool's preset.
const liveRequired = [
  ...commonRequired,
  { role: 'region', name: 'Live view', count: 1, ...visible },
  { role: 'heading', name: 'Live view', level: 2, ...visible },
  { role: 'status', name: 'Live', live: 'polite', ...visible },
  { role: 'button', name: 'Following live', pressed: true, ...visible },
  { role: 'tablist', name: 'Live resource', count: 1, ...visible },
  { role: 'tab', name: 'Terminal', disabled: false, ...visible },
  { role: 'tab', name: 'Browser', disabled: false, ...visible },
  { role: 'tab', name: 'Files', disabled: false, ...visible },
  { role: 'tab', name: 'Operations', disabled: false, ...visible },
];
const otherTabs = name => [
  ...['Terminal', 'Browser', 'Files', 'Operations'].filter(tab => tab !== name)
    .map(tab => ({ role: 'tab', name: tab, selected: false, disabled: false, ...visible })),
];
const terminalRequired = [
  ...liveRequired,
  { role: 'tab', name: 'Terminal', ...terminalSelected },
  ...otherTabs('Terminal'),
  { role: 'tabpanel', name: 'Terminal', ...visible },
];
const browserRequired = [
  ...liveRequired,
  { role: 'tab', name: 'Browser', ...browserSelected },
  ...otherTabs('Browser'),
  { role: 'tabpanel', name: 'Browser', ...visible },
  { role: 'combobox', name: 'Browser tab', ...visible },
  { role: 'textbox', name: 'Browser address', ...visible },
  { role: 'button', name: 'Open new tab', ...visible },
  { role: 'group', name: 'Browser controls', ...visible },
  { role: 'button', name: 'Navigate', ...visible },
  { role: 'button', name: 'Close tab', ...visible },
  { role: 'button', name: 'Stop browser', ...visible },
  { role: 'status', name: 'Browser idle', live: 'polite', ...visible },
  { role: 'status', name: 'No browser action yet.', live: 'polite', ...visible },
];
const otherSelectedTabs = name => [
  ...['Terminal', 'Browser', 'Files', 'Operations'].filter(tab => tab !== name)
    .map(tab => ({ role: 'tab', name: tab, selected: true, ...visible })),
];
const liveForbidden = [
  ...commonForbidden,
];
const terminalForbidden = [
  ...liveForbidden,
  ...otherSelectedTabs('Terminal'),
  { role: 'tabpanel', name: 'Browser', ...visible },
  { role: 'tabpanel', name: 'Files', ...visible },
  { role: 'tabpanel', name: 'Operations', ...visible },
];
const browserForbidden = [
  ...liveForbidden,
  ...otherSelectedTabs('Browser'),
  { role: 'tabpanel', name: 'Terminal', ...visible },
  { role: 'tabpanel', name: 'Files', ...visible },
  { role: 'tabpanel', name: 'Operations', ...visible },
];

// Work: master-detail with one AI activity region, the Activity filter and the selected work.
const workRequired = [
  ...commonRequired,
  { role: 'region', name: 'AI activity', count: 1, ...visible },
  { role: 'heading', name: 'AI activity', level: 2, ...visible },
  { role: 'combobox', name: 'Activity filter', count: 1, ...visible },
  { role: 'navigation', name: 'Workspace sessions', ...visible },
];
const workForbidden = [
  ...commonForbidden,
  { role: 'tablist', name: 'Live resource', ...visible },
  { role: 'tabpanel', name: 'Terminal', ...visible },
  { role: 'tabpanel', name: 'Browser', ...visible },
];

const filesRequired = [
  ...liveRequired,
  { role: 'tab', name: 'Files', ...filesSelected },
  ...otherTabs('Files'),
  { role: 'tabpanel', name: 'Files', ...visible },
  { role: 'navigation', name: 'Workspace breadcrumbs', ...visible },
  { role: 'list', name: 'Workspace files', ...visible },
  { role: 'status', parentRole: 'tabpanel', parentName: 'Files', live: 'polite', ...visible, count: 1 },
];
const filesForbidden = [
  ...liveForbidden,
  ...otherSelectedTabs('Files'),
  { role: 'tabpanel', name: 'Terminal', ...visible },
  { role: 'tabpanel', name: 'Browser', ...visible },
  { role: 'tabpanel', name: 'Operations', ...visible },
  { role: 'combobox', name: 'Browser tab', ...visible },
  { role: 'textbox', name: 'Browser address', ...visible },
];

// Overview is the default view; live-terminal interactions share this preset. Both expose the
// same flat-IA shell facts, so the required set asserts the shell and never mistakes one view for
// another. View-specific facts live in the Live/Work presets below.
export const panelNormalExpectation = Object.freeze({
  required: Object.freeze([...commonRequired].map(Object.freeze)),
  forbidden: Object.freeze([
    ...terminalForbidden,
    machineSelected,
    { role: 'option', namePrefix: 'Missing session ', selected: true, ...visible },
    { role: 'tabpanel', name: 'Browser', ...visible },
    { role: 'combobox', name: 'Browser tab', ...visible },
    { role: 'textbox', name: 'Browser address', ...visible },
    { role: 'button', name: 'Open new tab', ...visible },
    { role: 'status', name: 'Browser idle', ...visible },
    { role: 'status', name: 'No browser action yet.', ...visible },
  ].map(Object.freeze)),
});

export const panelBrowserExpectation = Object.freeze({
  required: Object.freeze(browserRequired.map(Object.freeze)),
  forbidden: Object.freeze(browserForbidden.map(Object.freeze)),
});

export const panelFilesExpectation = Object.freeze({
  required: Object.freeze(filesRequired.map(Object.freeze)),
  forbidden: Object.freeze(filesForbidden.map(Object.freeze)),
});

// With a preview open the Files tabpanel carries two live statuses (listing and preview). The <pre>
// is an excluded tag, so file content is never a semantic name; only the two controls are asserted.
const filesPreviewRequired = [
  ...filesRequired.filter(fact => !(fact.role === 'status' && fact.parentRole === 'tabpanel' && fact.parentName === 'Files')),
  { role: 'status', parentRole: 'tabpanel', parentName: 'Files', live: 'polite', ...visible, count: 2 },
  { role: 'button', name: 'Close preview', parentRole: 'tabpanel', parentName: 'Files', disabled: false, ...visible },
  { role: 'button', namePrefix: 'Preview ', ...visible },
];

export const panelFilesPreviewExpectation = Object.freeze({
  required: Object.freeze(filesPreviewRequired.map(Object.freeze)),
  forbidden: Object.freeze(filesForbidden.map(Object.freeze)),
});

// With a diff open the Files tabpanel carries two live statuses (listing and diff). The <pre> is an
// excluded tag, so neither diff content nor a host path can become a semantic name: this preset
// asserts only the roles/names of the per-write-row button, the honest status and Close diff.
const filesDiffRequired = [
  ...filesRequired.filter(fact => !(fact.role === 'status' && fact.parentRole === 'tabpanel' && fact.parentName === 'Files')),
  { role: 'status', parentRole: 'tabpanel', parentName: 'Files', live: 'polite', ...visible, count: 2 },
  { role: 'button', name: 'Show what changed', ...visible },
  { role: 'button', name: 'Close diff', parentRole: 'tabpanel', parentName: 'Files', disabled: false, ...visible },
];

export const panelFileDiffExpectation = Object.freeze({
  required: Object.freeze(filesDiffRequired.map(Object.freeze)),
  forbidden: Object.freeze(filesForbidden.map(Object.freeze)),
});

const operationsRequired = [
  ...liveRequired,
  { role: 'tab', name: 'Operations', ...operationsSelected },
  ...otherTabs('Operations'),
  { role: 'tabpanel', name: 'Operations', ...visible },
  { role: 'status', parentRole: 'tabpanel', parentName: 'Operations', live: 'polite', ...visible, count: 1 },
];
const operationsForbidden = [
  ...liveForbidden,
  ...otherSelectedTabs('Operations'),
  { role: 'tabpanel', name: 'Terminal', ...visible },
  { role: 'tabpanel', name: 'Browser', ...visible },
  { role: 'tabpanel', name: 'Files', ...visible },
  { role: 'combobox', name: 'Browser tab', ...visible },
  { role: 'textbox', name: 'Browser address', ...visible },
];

export const panelOperationsExpectation = Object.freeze({
  required: Object.freeze(operationsRequired.map(Object.freeze)),
  forbidden: Object.freeze(operationsForbidden.map(Object.freeze)),
});

export const panelMissingSessionExpectation = Object.freeze({
  required: Object.freeze([
    ...workRequired,
    { role: 'option', namePrefix: 'Missing session ', selected: true, ...visible },
    oneSelectedSessionOption,
    { role: 'alert', namePrefix: 'Session ', nameSuffix: 'No other Session was substituted.', live: 'assertive', ...visible },
  ].map(Object.freeze)),
  forbidden: Object.freeze([
    ...workForbidden.filter(fact => fact.role !== 'alert' && fact.name !== auditNotes.unreadable),
    machineSelected,
    { role: 'tabpanel', name: 'Browser', ...visible },
  ].map(Object.freeze)),
});

export const panelUnreadableAuditExpectation = Object.freeze({
  required: Object.freeze([
    ...workRequired,
    machineSelected,
    oneSelectedSessionOption,
    { role: 'status', namePrefix: auditNotes.unreadable, live: 'polite', ...visible },
  ].map(Object.freeze)),
  forbidden: Object.freeze([
    ...workForbidden.filter(fact => fact.name !== auditNotes.unreadable),
    { role: 'tabpanel', name: 'Browser', ...visible },
  ].map(Object.freeze)),
});

export const panelEmptyAuditExpectation = Object.freeze({
  required: Object.freeze([
    ...workRequired,
    machineSelected,
    oneSelectedSessionOption,
    // Approved E1 copy has a trailing "Open Activity" action in the accessible name
    // (panel_workspace.rs:307). Match the closed copy prefix plus role/live/visibility/count=1;
    // exact equality would reject the shipped empty state for a cosmetic CTA suffix.
    { role: 'status', namePrefix: auditNotes.deviceEmpty, live: 'polite', ...visible },
  ].map(Object.freeze)),
  forbidden: Object.freeze([
    ...workForbidden.filter(fact => fact.name !== auditNotes.deviceEmpty),
    { role: 'tabpanel', name: 'Browser', ...visible },
  ].map(Object.freeze)),
});

export const auditNoteNames = auditNotes;

export const deviceUiSemanticExpectations = Object.freeze({
  panelNormal: panelNormalExpectation,
  panelBrowser: panelBrowserExpectation,
  panelFiles: panelFilesExpectation,
  panelFilesPreview: panelFilesPreviewExpectation,
  panelOperations: panelOperationsExpectation,
  panelMissingSession: panelMissingSessionExpectation,
  panelUnreadableAudit: panelUnreadableAuditExpectation,
  panelEmptyAudit: panelEmptyAuditExpectation,
  panelFileDiff: panelFileDiffExpectation,
});
