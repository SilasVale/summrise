// A deterministic DOM for the host-page tests.
//
// WHY NOT jsdom: this package declares no DOM dependency, and `npm test` must stay offline. The
// existing platform-matrix suite already evaluates the REAL host.js against a hand-rolled stub for
// exactly that reason. This fixture is the same idea, one step further: it parses the REAL
// host.html / offline.html into a small tree and supplies the handful of DOM members the pages use,
// so the tests exercise the shipped documents and scripts instead of string-matching them.
//
// SCOPE: enough of the DOM for host.html + host.js and offline.html's inline script -
// elements, attributes, classList, dataset, hidden/disabled/value, textContent, events, focus,
// getBoundingClientRect, createElement/appendChild/removeChild, ResizeObserver and timers that do
// not keep the test process alive. It is NOT a browser: no layout, no CSS, no navigation, no
// bubbling beyond a single element.
const VOID = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);
const RAW_TEXT = new Set(["script", "style"]);
const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\u00a0" };

function decodeEntities(text) {
  return text.replace(/&(#x[0-9a-f]+|#[0-9]+|[a-z]+);/gi, (whole, name) => {
    if (name[0] === "#") {
      const code = name[1] === "x" || name[1] === "X" ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
      return Number.isFinite(code) ? String.fromCodePoint(code) : whole;
    }
    const named = ENTITIES[name.toLowerCase()];
    return named === undefined ? whole : named;
  });
}

/** Parse the attribute list of one start tag into [name, value] pairs. */
function parseAttributes(source) {
  const attributes = [];
  const re = /([^\s=/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
  let match;
  while ((match = re.exec(source)) !== null) {
    attributes.push([match[1].toLowerCase(), decodeEntities(match[2] ?? match[3] ?? match[4] ?? "")]);
  }
  return attributes;
}

/** Index of the `>` that closes a start tag, ignoring `>` inside quoted values. */
function tagEnd(source, from) {
  let quote = "";
  for (let i = from; i < source.length; i += 1) {
    const ch = source[i];
    if (quote) {
      if (ch === quote) quote = "";
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === ">") {
      return i;
    }
  }
  return source.length - 1;
}

class Node {
  constructor(ownerDocument) {
    this.ownerDocument = ownerDocument;
    this.parentNode = null;
    this.childNodes = [];
  }

  get parentElement() {
    return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null;
  }

  appendChild(node) {
    node.parentNode = this;
    this.childNodes.push(node);
    return node;
  }

  removeChild(node) {
    const index = this.childNodes.indexOf(node);
    if (index === -1) throw new Error("removeChild: not a child");
    this.childNodes.splice(index, 1);
    node.parentNode = null;
    return node;
  }
}

class Text extends Node {
  constructor(ownerDocument, data) {
    super(ownerDocument);
    this.nodeType = 3;
    this.data = data;
  }

  get textContent() {
    return this.data;
  }

  set textContent(value) {
    this.data = String(value);
  }
}

class Element extends Node {
  constructor(ownerDocument, tagName) {
    super(ownerDocument);
    this.nodeType = 1;
    this.localName = tagName.toLowerCase();
    this.tagName = this.localName.toUpperCase();
    this.attributes = new Map();
    this.listeners = new Map();
    this._value = "";
  }

  // ── tree ─────────────────────────────────────────────────────────────────────────────────────
  get children() {
    return this.childNodes.filter((node) => node.nodeType === 1);
  }

  get firstChild() {
    return this.childNodes[0] ?? null;
  }

  // ── attributes ───────────────────────────────────────────────────────────────────────────────
  setAttribute(name, value) {
    this.attributes.set(String(name).toLowerCase(), String(value));
  }

  getAttribute(name) {
    const key = String(name).toLowerCase();
    return this.attributes.has(key) ? this.attributes.get(key) : null;
  }

  hasAttribute(name) {
    return this.attributes.has(String(name).toLowerCase());
  }

  removeAttribute(name) {
    this.attributes.delete(String(name).toLowerCase());
  }

  get id() {
    return this.getAttribute("id") ?? "";
  }

  get className() {
    return this.getAttribute("class") ?? "";
  }

  get classList() {
    const element = this;
    const classes = () => element.className.split(/\s+/).filter(Boolean);
    const write = (list) => element.setAttribute("class", list.join(" "));
    return {
      add(...names) { const list = classes(); for (const name of names) if (!list.includes(name)) list.push(name); write(list); },
      remove(...names) { write(classes().filter((name) => !names.includes(name))); },
      contains(name) { return classes().includes(name); },
      toggle(name, force) {
        const has = classes().includes(name);
        const want = force === undefined ? !has : Boolean(force);
        if (want && !has) this.add(name);
        if (!want && has) this.remove(name);
        return want;
      },
    };
  }

  get dataset() {
    const element = this;
    return new Proxy({}, {
      get(_target, prop) {
        if (typeof prop !== "string") return undefined;
        const name = "data-" + prop.replace(/[A-Z]/g, (ch) => "-" + ch.toLowerCase());
        return element.getAttribute(name);
      },
      set(_target, prop, value) {
        const name = "data-" + String(prop).replace(/[A-Z]/g, (ch) => "-" + ch.toLowerCase());
        element.setAttribute(name, value);
        return true;
      },
    });
  }

  // ── reflected properties ────────────────────────────────────────────────────────────────────
  get hidden() { return this.hasAttribute("hidden"); }
  set hidden(value) { if (value) this.setAttribute("hidden", ""); else this.removeAttribute("hidden"); }

  get disabled() { return this.hasAttribute("disabled"); }
  set disabled(value) { if (value) this.setAttribute("disabled", ""); else this.removeAttribute("disabled"); }

  get value() { return this._value !== "" ? this._value : (this.getAttribute("value") ?? ""); }
  set value(next) { this._value = String(next); }

  get tabIndex() {
    const raw = this.getAttribute("tabindex");
    return raw === null ? 0 : Number(raw);
  }

  set tabIndex(next) { this.setAttribute("tabindex", String(next)); }

  get textContent() {
    return this.childNodes.map((node) => node.textContent).join("");
  }

  set textContent(value) {
    this.childNodes = [];
    if (String(value) !== "") this.appendChild(new Text(this.ownerDocument, String(value)));
  }

  // ── queries ─────────────────────────────────────────────────────────────────────────────────
  matches(selector) {
    return parseSelector(selector).some((group) => matchesGroup(this, group));
  }

  closest(selector) {
    let node = this;
    while (node && node.nodeType === 1) {
      if (node.matches(selector)) return node;
      node = node.parentNode;
    }
    return null;
  }

  querySelectorAll(selector) {
    const groups = parseSelector(selector);
    const found = [];
    for (const node of descendants(this)) {
      if (groups.some((group) => matchesGroup(node, group))) found.push(node);
    }
    return found;
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] ?? null;
  }

  // ── events / focus / geometry ───────────────────────────────────────────────────────────────
  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(listener);
  }

  removeEventListener(type, listener) {
    const list = this.listeners.get(type) ?? [];
    const index = list.indexOf(listener);
    if (index !== -1) list.splice(index, 1);
  }

  dispatchEvent(event) {
    event.target = event.target ?? this;
    for (const listener of this.listeners.get(event.type) ?? []) listener.call(this, event);
    return !event.defaultPrevented;
  }

  click() {
    this.dispatchEvent(makeEvent("click"));
  }

  focus() {
    this.ownerDocument.activeElement = this;
  }

  getBoundingClientRect() {
    // No layout in this fixture: a zero box is what host.js maps to `place(null)`.
    return { x: 0, y: 0, width: 0, height: 0, top: 0, left: 0, right: 0, bottom: 0 };
  }
}

class Document extends Node {
  constructor() {
    super(null);
    this.nodeType = 9;
    this.documentElement = null;
    this.activeElement = null;
    this.hidden = false;
    this.listeners = new Map();
  }

  createElement(tagName) {
    return new Element(this, tagName);
  }

  createTextNode(data) {
    return new Text(this, data);
  }

  getElementById(id) {
    for (const node of descendants(this.documentElement)) if (node.id === id) return node;
    return null;
  }

  querySelectorAll(selector) {
    return this.documentElement ? this.documentElement.querySelectorAll(selector) : [];
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] ?? null;
  }

  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(listener);
  }

  dispatchEvent(event) {
    for (const listener of this.listeners.get(event.type) ?? []) listener.call(this, event);
    return !event.defaultPrevented;
  }
}

function* descendants(root) {
  if (!root) return;
  for (const node of root.childNodes) {
    if (node.nodeType === 1) {
      yield node;
      yield* descendants(node);
    }
  }
}

/** Parse an HTML document into a Document (tolerant: unknown close tags are ignored). */
export function parseHtml(source) {
  const document = new Document();
  const stack = [document];
  let i = 0;
  while (i < source.length) {
    const current = stack[stack.length - 1];
    if (source.startsWith("<!--", i)) {
      const end = source.indexOf("-->", i + 4);
      i = end === -1 ? source.length : end + 3;
      continue;
    }
    if (source[i] === "<" && source.startsWith("<!", i)) {
      i = source.indexOf(">", i) + 1 || source.length;
      continue;
    }
    if (source[i] === "<" && source.startsWith("</", i)) {
      const end = source.indexOf(">", i);
      const name = source.slice(i + 2, end).trim().toLowerCase();
      i = end + 1;
      for (let depth = stack.length - 1; depth > 0; depth -= 1) {
        if (stack[depth].localName === name) { stack.length = depth; break; }
      }
      continue;
    }
    if (source[i] === "<") {
      const end = tagEnd(source, i + 1);
      const raw = source.slice(i + 1, end);
      i = end + 1;
      const selfClosing = /\/\s*$/.test(raw);
      const body = selfClosing ? raw.replace(/\/\s*$/, "") : raw;
      const nameMatch = /^([^\s/>]+)/.exec(body);
      if (!nameMatch) continue;
      const element = new Element(document, nameMatch[1]);
      for (const [name, value] of parseAttributes(body.slice(nameMatch[0].length))) element.setAttribute(name, value);
      current.appendChild(element);
      if (!selfClosing && !VOID.has(element.localName)) stack.push(element);
      if (RAW_TEXT.has(element.localName)) {
        const close = source.toLowerCase().indexOf("</" + element.localName, i);
        const textEnd = close === -1 ? source.length : close;
        if (textEnd > i) element.appendChild(new Text(document, source.slice(i, textEnd)));
        i = close === -1 ? source.length : source.indexOf(">", close) + 1;
      }
      continue;
    }
    const next = source.indexOf("<", i);
    const text = source.slice(i, next === -1 ? source.length : next);
    current.appendChild(new Text(document, decodeEntities(text)));
    i = next === -1 ? source.length : next;
  }
  document.documentElement = document.childNodes.find((node) => node.nodeType === 1) ?? null;
  return document;
}

// ── a very small selector engine: comma groups, descendant combinators, tag/#id/.class/[attr] ───
function parseCompound(text) {
  const compound = { tag: null, id: null, classes: [], attributes: [] };
  const re = /([a-zA-Z][\w-]*|\*)|#([\w-]+)|\.([\w-]+)|\[([\w-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]\s]+)))?\]/g;
  let match;
  while ((match = re.exec(text)) !== null) {
    if (match[1]) compound.tag = match[1].toLowerCase();
    else if (match[2]) compound.id = match[2];
    else if (match[3]) compound.classes.push(match[3]);
    else if (match[4]) compound.attributes.push({ name: match[4].toLowerCase(), value: match[5] ?? match[6] ?? match[7] });
  }
  return compound;
}

function parseSelector(selector) {
  return String(selector).split(",").map((part) => part.trim()).filter(Boolean)
    .map((part) => part.split(/\s+/).map(parseCompound));
}

function matchesCompound(element, compound) {
  if (compound.tag && compound.tag !== "*" && element.localName !== compound.tag) return false;
  if (compound.id && element.id !== compound.id) return false;
  for (const name of compound.classes) if (!element.classList.contains(name)) return false;
  for (const attribute of compound.attributes) {
    if (!element.hasAttribute(attribute.name)) return false;
    if (attribute.value !== undefined && element.getAttribute(attribute.name) !== attribute.value) return false;
  }
  return true;
}

function matchesGroup(element, group) {
  let index = group.length - 1;
  if (!matchesCompound(element, group[index])) return false;
  let node = element.parentElement;
  for (index -= 1; index >= 0; index -= 1) {
    while (node && !matchesCompound(node, group[index])) node = node.parentElement;
    if (!node) return false;
    node = node.parentElement;
  }
  return true;
}

function makeEvent(type) {
  return {
    type,
    target: null,
    defaultPrevented: false,
    preventDefault() { this.defaultPrevented = true; },
  };
}

/**
 * Build a DOM from an HTML string plus the globals the page scripts read.
 * `options.search` is the `?query` the page was loaded with; `options.window` adds bridges.
 */
export function createDom(html, options = {}) {
  const document = parseHtml(html);
  const location = {
    search: options.search ?? "",
    href: options.href ?? "file:///app/src/page.html" + (options.search ?? ""),
    reloadCount: 0,
    reload() { this.reloadCount += 1; },
  };
  const navigator = { language: options.language ?? "en-US" };
  const windowListeners = new Map();
  const window = {
    document,
    location,
    navigator,
    console,
    addEventListener(type, listener) {
      if (!windowListeners.has(type)) windowListeners.set(type, []);
      windowListeners.get(type).push(listener);
    },
    removeEventListener() {},
  };
  Object.assign(window, options.window ?? {});

  const timers = [];
  const globals = {
    window,
    document,
    location,
    navigator,
    console,
    URLSearchParams,
    // Timers record but never fire: a test that needs a callback calls it explicitly, and nothing
    // keeps the node:test process alive after the last assertion.
    setTimeout(callback) { timers.push(callback); return timers.length; },
    clearTimeout() {},
    setInterval(callback) { timers.push(callback); return timers.length; },
    clearInterval() {},
    requestAnimationFrame() { return 0; },
    cancelAnimationFrame() {},
    ResizeObserver: class ResizeObserver {
      constructor(callback) { this.callback = callback; }
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  };

  /** Run a page script with the DOM globals in scope (host.js is an IIFE; inline scripts too). */
  function run(source) {
    new Function(...Object.keys(globals), source)(...Object.values(globals));
  }

  function runInlineScripts() {
    for (const script of document.querySelectorAll("script")) {
      if (!script.hasAttribute("src") && script.textContent.trim() !== "") run(script.textContent);
    }
  }

  /** Let every promise chain the page started settle (each setImmediate drains the microtasks). */
  async function flush(turns = 6) {
    for (let turn = 0; turn < turns; turn += 1) await new Promise((resolve) => setImmediate(resolve));
  }

  return { document, window, location, navigator, globals, timers, run, runInlineScripts, flush };
}
