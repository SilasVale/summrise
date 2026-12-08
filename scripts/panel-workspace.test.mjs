import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const sourceUrl = new URL("../device/device/assets/panel-workspace.js", import.meta.url);
const source = readFileSync(sourceUrl, "utf8");
const helperStart = source.indexOf("  function statusLabel(");
const helperEnd = source.indexOf("  async function pollWorkspace(", helperStart);
assert.ok(helperStart >= 0 && helperEnd > helperStart, "production workspace render helpers must be extractable");
// The live Browser target renderer sits after pollWorkspace, so it needs its own extractable slice.
const targetsStart = source.indexOf("  function renderTargets(", helperEnd);
const targetsEnd = source.indexOf("  async function listTargets(", targetsStart);
assert.ok(targetsStart > helperEnd && targetsEnd > targetsStart, "the live browser target renderer must be extractable");
const actionStart = source.indexOf("  function browserAction(", targetsEnd);
const actionEnd = source.indexOf("  for (const tab of tabs) {", actionStart);
assert.ok(actionStart > targetsEnd && actionEnd > actionStart, "the browser action runner must be extractable");
const helperSource = source.slice(helperStart, helperEnd)
  + "\n" + source.slice(targetsStart, targetsEnd)
  + "\n" + source.slice(actionStart, actionEnd)
  + "\nglobalThis.reconcileEvents = reconcileEvents;\nglobalThis.setEmptyState = setEmptyState;"
  + "\nglobalThis.markBoundedList = markBoundedList;"
  + "\nglobalThis.renderWorkspace = renderWorkspace;"
  + "\nglobalThis.renderOperations = typeof renderOperations === \"function\" ? renderOperations : undefined;"
  + "\nglobalThis.setWorkspaceStatus = typeof setWorkspaceStatus === \"function\" ? setWorkspaceStatus : undefined;"
  // Resolved lazily so a missing Address guard fails the guard tests, not every page harness.
  + "\nglobalThis.addressGuard = () => ({ prefillAddress, markAddressEdited, focusAddress, blurAddress, releaseAddress, selectTarget, submitOpen, submitNavigate, editSequence: () => addressEditSequence });";

class Element {
  constructor(tag = "div") {
    this.tagName = tag.toUpperCase();
    this.className = "";
    this.id = "";
    this.dataset = {};
    this.attributes = {};
    this.children = [];
    this.parent = null;
    this.text = "";
    this.textWrites = 0;
    this.hidden = false;
  }

  get textContent() {
    return this.text + this.children.map((child) => child.textContent).join("");
  }

  set textContent(value) {
    this.textWrites += 1;
    this.text = String(value);
    for (const child of this.children) child.parent = null;
    this.children = [];
  }

  setAttribute(name, value) {
    this.attributeWrites = (this.attributeWrites ?? 0) + 1;
    this.attributes[name] = String(value);
  }

  getAttribute(name) {
    return Object.hasOwn(this.attributes, name) ? this.attributes[name] : null;
  }

  hasAttribute(name) {
    return Object.hasOwn(this.attributes, name);
  }

  removeAttribute(name) {
    this.attributeWrites = (this.attributeWrites ?? 0) + 1;
    delete this.attributes[name];
  }

  addEventListener(type, listener, options = {}) {
    this.listeners ??= {};
    (this.listeners[type] ??= []).push({ listener, capture: options === true || options?.capture === true });
  }

  append(...nodes) {
    for (const node of nodes) {
      if (node.parent) node.remove();
      node.parent = this;
      this.children.push(node);
    }
  }

  replaceChildren(...nodes) {
    for (const child of this.children) child.parent = null;
    this.children = [];
    this.append(...nodes);
  }

  after(...nodes) {
    if (!this.parent) return;
    let index = this.parent.children.indexOf(this);
    for (const node of nodes) {
      if (node.parent) node.remove();
      node.parent = this.parent;
      index += 1;
      this.parent.children.splice(index, 0, node);
    }
  }

  insertBefore(node, before) {
    if (node.parent) node.remove();
    node.parent = this;
    const index = before ? this.children.indexOf(before) : -1;
    this.children.splice(index === -1 ? this.children.length : index, 0, node);
  }

  remove() {
    if (!this.parent) return;
    const index = this.parent.children.indexOf(this);
    if (index !== -1) this.parent.children.splice(index, 1);
    this.parent = null;
  }

  matches(selector) {
    if (selector.startsWith(".")) return this.className.split(/\s+/).includes(selector.slice(1));
    const attribute = /^\[([^=\]]+)(?:="([^"]*)")?\]$/.exec(selector);
    if (attribute) {
      const [, name, value] = attribute;
      const actual = name.startsWith("data-")
        ? this.dataset[name.slice(5).replace(/-([a-z])/g, (_, letter) => letter.toUpperCase())]
        : this.attributes[name];
      return value === undefined ? actual !== undefined : actual === value;
    }
    return this.tagName === selector.toUpperCase();
  }

  querySelectorAll(selector) {
    const parts = selector.trim().split(/\s+/);
    const matches = [];
    const visit = (node) => {
      for (const child of node.children) {
        let current = child;
        let matched = true;
        for (let index = parts.length - 1; index >= 0; index -= 1) {
          if (!current || !current.matches(parts[index])) {
            matched = false;
            break;
          }
          current = current.parent;
        }
        if (matched) matches.push(child);
        visit(child);
      }
    };
    visit(this);
    return matches;
  }

  querySelector(selector) {
    return this.querySelectorAll(selector)[0] ?? null;
  }

  contains(other) {
    for (let node = other; node; node = node.parent) if (node === this) return true;
    return false;
  }

  closest(selector) {
    const wanted = selector.startsWith(".") ? null : selector.toLowerCase();
    const wantedClass = selector.startsWith(".") ? selector.slice(1) : null;
    for (let node = this; node; node = node.parent) {
      if (wantedClass && String(node.className || "").split(/\s+/).includes(wantedClass)) return node;
      if (wanted && String(node.tagName || "").toLowerCase() === wanted) return node;
    }
    return null;
  }
}

class TestResizeObserver {
  static instances = [];

  constructor(callback) {
    this.callback = callback;
    this.targets = [];
    TestResizeObserver.instances.push(this);
  }

  observe(target) {
    this.targets.push(target);
  }

  disconnect() {
    this.targets = [];
  }
}

function snapshot(node) {
  return {
    tag: node.tagName,
    className: node.className,
    id: node.id,
    dataset: { ...node.dataset },
    attributes: { ...node.attributes },
    text: node.text,
    hidden: node.hidden,
    children: node.children.map(snapshot),
  };
}

function createPage(activity) {
  const byId = (id) => activity.children.find((child) => child.id === id) ?? null;
  const context = vm.createContext({
    activity,
    byId,
    // renderWorkspace's status/count/browser tail reads these module-scope bindings; the extracted
    // slice is exercised only for the empty-note branch, so inert stand-ins keep that tail a no-op.
    workspaceStatus: null,
    latestView: null,
    latestBrowserEventSignature: null,
    operation: new Element("p"),
    browserVisible: false,
    selectedTarget: "",
    // The live target renderer and the Address guard read these module-scope bindings; the harness
    // supplies plain Elements and inert cast stubs so the extracted slice runs without the real page.
    browserTargets: [],
    browserStopped: false,
    targetSelect: new Element("select"),
    address: new Element("input"),
    addressDirty: false,
    addressFocused: false,
    stopCast: () => {},
    clearFrame: () => {},
    scheduleCast: () => {},
    browserStatus: new Element("p"),
    browserActionQueue: Promise.resolve(),
    browserActionGeneration: 0,
    retired: false,
    selectedSession: "machine",
    call: async () => ({}),
    addressEditSequence: 0,
    addressHint: new Element("span"),
    follow: false,
    listTargets: () => {},
    showView: () => {},
    opsList: new Element("ul"),
    opsStatus: new Element("p"),
    document: { createElement: (tag) => new Element(tag), getElementById: byId },
  });
  vm.runInNewContext(helperSource, context, { filename: sourceUrl.pathname });
  return {
    activity,
    context,
    reconcile: context.reconcileEvents,
    setEmptyState: context.setEmptyState,
    render: context.renderWorkspace,
    renderOps: context.renderOperations,
    opsList: context.opsList,
    opsStatus: context.opsStatus,
  };
}

function workspace(notes = []) {
  const activity = new Element("section");
  activity.id = "workspace-events";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  activity.append(list);
  for (const note of notes) activity.append(note);
  return { ...createPage(activity), list };
}

// SSR's #workspace-events order: header, session bar, optional counts row, optional bounded note,
// the state region (the unreadable note, the empty note, or the event-scroll wrapper), then the
// session explanation (optionally a missing-Session alert) and the End button. The counts row and
// bounded note SSR omits on an unreadable page belong before the state region.
function ssrWorkspace({ alert = false, region = "unreadable" } = {}) {
  const activity = new Element("section");
  activity.id = "workspace-events";
  const header = new Element("header");
  header.className = "workspace-pane-head";
  const bar = new Element("div");
  bar.className = "workspace-session-bar";
  activity.append(header, bar);
  if (region === "unreadable" || region === "empty") {
    const id = region === "unreadable" ? "workspace-unreadable" : "workspace-empty";
    const text = region === "unreadable"
      ? "The activity record could not be read. Nothing is shown until it is available."
      : "No call has been recorded on this machine.";
    activity.append(noteElement(id, text));
  } else if (region === "scroll") {
    const scroll = new Element("div");
    scroll.className = "workspace-event-scroll";
    const list = new Element("ol");
    list.className = "workspace-event-list";
    list.id = "workspace-event-list";
    scroll.append(list);
    activity.append(scroll);
  }
  if (alert) {
    const notice = new Element("p");
    notice.className = "workspace-note";
    notice.attributes.role = "alert";
    notice.textContent = "Session session-missing is not in this workspace window. No other Session was substituted.";
    activity.append(notice);
  }
  const end = new Element("button");
  end.id = "session-end";
  end.className = "workspace-session-end";
  activity.append(end);
  return { ...createPage(activity), end };
}

// The Browser pane's live target renderer and Address guard run against plain Elements: this page
// exposes the same context the real event listeners mutate, without the rest of the panel page.
function browserPage() {
  const activity = new Element("section");
  activity.id = "workspace-events";
  const page = createPage(activity);
  return {
    ...page,
    guard: () => {
      assert.equal(typeof page.context.addressGuard, "function", "the Address guard helpers must be extractable");
      return page.context.addressGuard();
    },
    renderTargets: (preferred = "") => page.context.renderTargets(BROWSER_TARGETS, preferred),
    address: page.context.address,
  };
}

const BROWSER_TARGETS = [
  { id: "target-a", title: "Target A", url: "https://a.test", type: "page" },
  { id: "target-b", title: "Target B", url: "https://b.test", type: "page" },
];

function noteElement(id, text) {
  const element = new Element("p");
  element.className = "workspace-note none";
  element.id = id;
  element.attributes.role = "status";
  element.textContent = text;
  return element;
}

// SSR's p.workspace-counts: three spans, "… call(s)", "… failures", "… refused".
function countsElement(calls, failures, refusals) {
  const counts = new Element("p");
  counts.className = "workspace-counts";
  for (const text of [`${calls} ${calls === 1 ? "call" : "calls"}`, `${failures} failures`, `${refusals} refused`]) {
    const span = new Element("span");
    span.textContent = text;
    counts.append(span);
  }
  return counts;
}

function workspaceSnapshot(overrides = {}) {
  return {
    events: [event(1)],
    audit_unreadable: false,
    counts: { calls: 1, failures: 0, refusals: 0 },
    truncated: false,
    missing_session: false,
    selected_session: "session-a",
    ...overrides,
  };
}

function unreadableSnapshot() {
  // An unreadable audit has no counts to report; the endpoint omits them rather than sending zeros.
  return workspaceSnapshot({ events: [], audit_unreadable: true, counts: null });
}

function countsText(row) {
  return [...row.children].map((child) => child.textContent);
}

function event(id, summary = "Original summary") {
  return {
    id,
    source_boot: "boot-a",
    key: `boot-a:${id}`,
    at_ms: id,
    time: "10:00:00",
    tool: "terminal.write",
    group: "terminal",
    summary,
    status: "ok",
    session: "session-a",
    txn: null,
    args: "command=fixture",
    outcome: "exit 0",
  };
}

test("a malformed later event key leaves the last valid DOM snapshot untouched", () => {
  const { activity, reconcile } = workspace();
  reconcile([event(1)]);
  const before = snapshot(activity);
  const malformed = { ...event(2), key: "" };

  assert.throws(() => reconcile([event(1, "Must not land"), malformed]), /missing its v1 key/);
  assert.deepEqual(snapshot(activity), before);
});

test("a duplicate later event key leaves the last valid DOM snapshot untouched", () => {
  const { activity, reconcile } = workspace();
  reconcile([event(1)]);
  const before = snapshot(activity);

  assert.throws(() => reconcile([event(1, "Must not land"), event(1)]), /duplicated/);
  assert.deepEqual(snapshot(activity), before);
});

test("valid event keys still reconcile updates, ordering, and removal", () => {
  const { activity, list, reconcile } = workspace();
  reconcile([event(1), event(2)]);
  const retained = list.querySelector('[data-event-key="boot-a:1"]');
  reconcile([event(2, "Second updated"), event(1, "First updated")]);

  assert.deepEqual([...list.children].map((row) => row.dataset.eventKey), ["boot-a:2", "boot-a:1"]);
  assert.equal(list.querySelector('[data-event-key="boot-a:1"]'), retained);
  assert.equal(retained.querySelector(".workspace-event-summary p").textContent, "First updated");
  reconcile([event(2)]);
  assert.deepEqual([...list.children].map((row) => row.dataset.eventKey), ["boot-a:2"]);
});

test("the empty note names the view's scope, not the whole device", () => {
  const deviceCopy = "No call has been recorded on this machine yet.";
  const sessionCopy = "No steps match these filters.";

  // SSR may have rendered either wording; the poll must keep the note in step with the selection.
  const existing = workspace([noteElement("workspace-empty", deviceCopy)]);
  existing.setEmptyState("workspace-empty", true);
  assert.equal(existing.activity.children.find((child) => child.id === "workspace-empty").textContent, sessionCopy);
  existing.setEmptyState("workspace-empty", false);
  assert.equal(existing.activity.children.find((child) => child.id === "workspace-empty").textContent, deviceCopy);

  // A note created by the poll carries the same scope and is announced.
  const created = workspace();
  created.setEmptyState("workspace-empty", true);
  const note = created.activity.children.find((child) => child.id === "workspace-empty");
  assert.equal(note.textContent, sessionCopy);
  assert.equal(note.attributes.role, "alert");
  assert.equal(note.hidden, false);

  const machine = workspace();
  machine.setEmptyState("workspace-empty", false);
  assert.equal(machine.activity.children.find((child) => child.id === "workspace-empty").textContent, deviceCopy);

  // The audit-unreadable note is not scope-dependent and never rewritten by an empty poll.
  const unreadable = workspace([noteElement("workspace-unreadable", "The activity record could not be read. Nothing is shown until it is available.")]);
  unreadable.setEmptyState("workspace-empty", true);
  assert.equal(
    unreadable.activity.children.find((child) => child.id === "workspace-unreadable").textContent,
    "The activity record could not be read. Nothing is shown until it is available.",
  );
});

test("a named-but-absent Session suppresses the empty note while a selected Session keeps its scoped note", () => {
  const snapshot = (overrides) => ({
    events: [],
    audit_unreadable: false,
    counts: { calls: 0, failures: 0, refusals: 0 },
    truncated: false,
    ...overrides,
  });

  // The poll mirrors SSR: a Session name that no longer resolves must not claim any scope is empty.
  const missing = workspace();
  missing.render(snapshot({ missing_session: true, selected_session: null }));
  assert.equal(missing.activity.children.some((child) => child.id === "workspace-empty"), false);
  assert.equal(missing.list.hidden, true);

  // The same empty snapshot with a selected Session says what is absent: that Session's calls.
  const selected = workspace();
  selected.render(snapshot({ missing_session: false, selected_session: "session-a" }));
  const note = selected.activity.children.find((child) => child.id === "workspace-empty");
  assert.equal(note.textContent, "No steps match these filters.");
  assert.equal(note.hidden, false);
  assert.equal(selected.list.hidden, true);
});

test("the bounded-window fade is measured on the list and clears at its end", () => {
  const activity = new Element("section");
  activity.id = "workspace-events";
  const wrapper = new Element("div");
  wrapper.className = "workspace-event-scroll";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  list.hidden = false;
  list.scrollHeight = 1000;
  list.clientHeight = 300;
  list.scrollTop = 0;
  wrapper.append(list);
  activity.append(wrapper);

  const byId = (id) => activity.children.find((child) => child.id === id) ?? null;
  const context = vm.createContext({ activity, byId, document: { createElement: (tag) => new Element(tag), getElementById: byId } });
  vm.runInNewContext(helperSource, context, { filename: sourceUrl.pathname });
  assert.equal(typeof context.markBoundedList, "function");

  context.markBoundedList();
  assert.equal(wrapper.dataset.scrollable, "true", "an overflowing list shows the fade");

  list.scrollTop = 700;
  context.markBoundedList();
  assert.equal(wrapper.dataset.scrollable, "false", "the fade clears when the end of the list is reached");

  list.scrollTop = 0;
  list.hidden = true;
  context.markBoundedList();
  assert.equal(wrapper.dataset.scrollable, "false", "a hidden list never shows the fade");
});

test("the bounded-window listener is capture-phase so a list created after load is measured", () => {
  // The first poll can create the list on empty/unreadable pages; binding the initial list only
  // would leave that later list without the end-of-list measurement.
  assert.match(source, /activity\.addEventListener\("scroll", markBoundedList, true\)/);
  assert.doesNotMatch(source, /querySelector\("\.workspace-event-list"\)\?\.addEventListener\("scroll"/);
});

test("the clipped list is a measured keyboard scroll region, not an always-on Tab stop", () => {
  const activity = new Element("section");
  activity.id = "workspace-events";
  const wrapper = new Element("div");
  wrapper.className = "workspace-event-scroll";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  list.hidden = false;
  list.scrollHeight = 1000;
  list.clientHeight = 300;
  list.scrollTop = 0;
  wrapper.append(list);
  activity.append(wrapper);
  // The region's explanation: SSR renders this note after the list whenever the audit window is
  // bounded, and the live layer may create/hide it later.
  const note = new Element("p");
  note.className = "workspace-note";
  note.id = "workspace-bounded";
  note.hidden = false;
  note.textContent = "The newest 200 lines; older lines are not shown.";
  activity.append(note);

  const byId = (id) => activity.children.find((child) => child.id === id) ?? null;
  const context = vm.createContext({ activity, byId, document: { createElement: (tag) => new Element(tag), getElementById: byId } });
  vm.runInNewContext(helperSource, context, { filename: sourceUrl.pathname });

  context.markBoundedList();
  assert.equal(list.getAttribute("tabindex"), "0", "a list that clips rows joins the natural keyboard order");
  assert.equal(list.getAttribute("aria-describedby"), "workspace-bounded", "the focused region is described by its bounds note");

  // Scrolling to the end clears the fade but the region still clips rows: it stays a Tab stop.
  list.scrollTop = 700;
  context.markBoundedList();
  assert.equal(wrapper.dataset.scrollable, "false", "the fade clears at the end of the list");
  assert.equal(list.getAttribute("tabindex"), "0", "an overflowing list stays focusable after its last row is shown");

  // A note that stopped applying is no longer the region's description.
  note.hidden = true;
  context.markBoundedList();
  assert.equal(list.getAttribute("aria-describedby"), null, "a hidden bounds note does not describe the region");

  // Resizing below 900px drops the max-height (the stylesheet unbounds the list), so measurement
  // reports no clip and the list must leave the tab order again instead of adding a dead stop.
  list.scrollHeight = 300;
  context.markBoundedList();
  assert.equal(list.getAttribute("tabindex"), null, "a list that shows every row is not a keyboard region");
  assert.equal(list.getAttribute("aria-describedby"), null, "a list whose note is hidden claims no description");

  // The same is true of a hidden list (empty/state views) and of a fresh page that never overflowed.
  list.hidden = true;
  list.scrollHeight = 1000;
  context.markBoundedList();
  assert.equal(list.getAttribute("tabindex"), null, "a hidden list never becomes a Tab stop");
});

test("a poll that creates the bounds note also describes the region in the same render", () => {
  const page = ssrWorkspace({ region: "scroll" });
  const list = page.activity.querySelector(".workspace-event-list");
  assert.ok(list, "the SSR scroll region is present");
  list.hidden = false;
  list.scrollHeight = 1000;
  list.clientHeight = 300;
  list.scrollTop = 0;

  page.render(workspaceSnapshot({ truncated: true }));
  assert.equal(list.getAttribute("tabindex"), "0", "an overflowing list is focusable");
  assert.equal(list.getAttribute("aria-describedby"), "workspace-bounded", "the created bounds note describes the region");
  const note = page.activity.children.find((child) => child.id === "workspace-bounded");
  assert.ok(note && !note.hidden, "the poll created the visible bounds note that explains the clip");

  // The bounded-window wording the live layer owns; SSR's audit-truncated page uses the 200-line one.
  page.render(workspaceSnapshot({ truncated: false }));
  assert.equal(list.getAttribute("tabindex"), "0", "the region stays focusable while it keeps clipping rows");
  assert.equal(list.getAttribute("aria-describedby"), null, "an unbounded window has no note describing it");
  assert.equal(note.hidden, true, "the note hides when the window is no longer bounded");
});

test("the visible bounds note describes the list even when every row fits", () => {
  // SSR describes the region whenever its window is truncated; it cannot know whether the rows fit
  // the viewport. The live layer must use the same rule — the description follows the note, not the
  // clip — or a truncated-but-fitting list loses at first measurement what SSR announced.
  const activity = new Element("section");
  activity.id = "workspace-events";
  const wrapper = new Element("div");
  wrapper.className = "workspace-event-scroll";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  list.hidden = false;
  list.scrollHeight = 300;
  list.clientHeight = 300; // The rows fit: no Tab stop, but the window is still bounded.
  list.scrollTop = 0;
  wrapper.append(list);
  activity.append(wrapper);
  const note = new Element("p");
  note.className = "workspace-note";
  note.id = "workspace-bounded";
  note.hidden = false;
  note.textContent = "Showing the newest 50 calls in this view.";
  activity.append(note);

  const byId = (id) => activity.children.find((child) => child.id === id) ?? null;
  const context = vm.createContext({ activity, byId, document: { createElement: (tag) => new Element(tag), getElementById: byId } });
  vm.runInNewContext(helperSource, context, { filename: sourceUrl.pathname });

  context.markBoundedList();
  assert.equal(list.getAttribute("tabindex"), null, "a list that shows every row is not a Tab stop");
  assert.equal(
    list.getAttribute("aria-describedby"),
    "workspace-bounded",
    "a visible bounds note still describes the region when the rows happen to fit",
  );

  // A bounded window that clips is both focusable and described.
  list.scrollHeight = 1000;
  context.markBoundedList();
  assert.equal(list.getAttribute("tabindex"), "0");
  assert.equal(list.getAttribute("aria-describedby"), "workspace-bounded");

  // An unbounded window hides the note, so there is nothing left to describe.
  note.hidden = true;
  context.markBoundedList();
  assert.equal(list.getAttribute("aria-describedby"), null, "a hidden bounds note does not describe the region");
});

test("a poll whose truncated window fits keeps the bounds description", () => {
  const page = ssrWorkspace({ region: "scroll" });
  const list = page.activity.querySelector(".workspace-event-list");
  assert.ok(list, "the SSR scroll region is present");
  list.hidden = false;
  list.scrollHeight = 300;
  list.clientHeight = 300; // Truncated window, but the visible rows fit the region.
  list.scrollTop = 0;

  page.render(workspaceSnapshot({ truncated: true }));
  assert.equal(list.getAttribute("tabindex"), null, "a fitting list adds no Tab stop");
  assert.equal(
    list.getAttribute("aria-describedby"),
    "workspace-bounded",
    "the visible bounds note describes the region in the same render, matching SSR",
  );
  const note = page.activity.children.find((child) => child.id === "workspace-bounded");
  assert.ok(note && !note.hidden, "the truncated window keeps its visible bounds note");

  page.render(workspaceSnapshot({ truncated: false }));
  assert.equal(list.getAttribute("aria-describedby"), null, "an unbounded window has no note describing it");
  assert.equal(note.hidden, true);
});

test("a content-height change re-measures the clipped list without resize, scroll or poll", () => {
  // Expanding or collapsing a row's Evidence <details> changes the list's content height but fires
  // none of the old triggers (resize, scroll, poll), so the measured Tab stop and fade could stay
  // stale — forever when polling is disconnected. The observer must re-run the measurement.
  const activity = new Element("section");
  activity.id = "workspace-events";
  const wrapper = new Element("div");
  wrapper.className = "workspace-event-scroll";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  list.hidden = false;
  list.scrollHeight = 1000;
  list.clientHeight = 300;
  list.scrollTop = 0;
  wrapper.append(list);
  activity.append(wrapper);
  const note = new Element("p");
  note.className = "workspace-note";
  note.id = "workspace-bounded";
  note.hidden = false;
  activity.append(note);

  const byId = (id) => activity.children.find((child) => child.id === id) ?? null;
  TestResizeObserver.instances = [];
  const context = vm.createContext({
    activity,
    byId,
    ResizeObserver: TestResizeObserver,
    document: { createElement: (tag) => new Element(tag), getElementById: byId },
  });
  vm.runInNewContext(helperSource, context, { filename: sourceUrl.pathname });

  context.markBoundedList();
  assert.equal(TestResizeObserver.instances.length, 1, "one observer watches the measured list");
  assert.equal(TestResizeObserver.instances[0].targets[0], list, "the clipped list itself is observed");
  assert.equal(list.getAttribute("tabindex"), "0", "the clipping list starts as a Tab stop");
  context.markBoundedList();
  assert.equal(TestResizeObserver.instances.length, 1, "repeated measurements do not stack observers");

  // Collapsing a row's details shrinks the content until the rows fit: the observer must apply the
  // measured rule now, with no resize, scroll or poll event in between.
  list.scrollHeight = 300;
  TestResizeObserver.instances[0].callback();
  assert.equal(list.getAttribute("tabindex"), null, "the observer re-measured the collapsed list");
});

test("a row's Evidence toggle re-measures the clipped list where ResizeObserver is unavailable", () => {
  const activity = new Element("section");
  activity.id = "workspace-events";
  const wrapper = new Element("div");
  wrapper.className = "workspace-event-scroll";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  list.hidden = false;
  list.scrollHeight = 1000;
  list.clientHeight = 300;
  list.scrollTop = 0;
  wrapper.append(list);
  activity.append(wrapper);
  const note = new Element("p");
  note.className = "workspace-note";
  note.id = "workspace-bounded";
  note.hidden = false;
  activity.append(note);

  const byId = (id) => activity.children.find((child) => child.id === id) ?? null;
  const context = vm.createContext({ activity, byId, document: { createElement: (tag) => new Element(tag), getElementById: byId } });
  vm.runInNewContext(helperSource, context, { filename: sourceUrl.pathname });
  assert.equal(context.ResizeObserver, undefined, "the harness models an environment without ResizeObserver");

  context.markBoundedList();
  const toggles = activity.listeners?.toggle ?? [];
  assert.equal(toggles.length, 1, "one toggle listener covers every row's details");
  assert.equal(toggles[0].capture, true, "toggle does not bubble, so the region listens in the capture phase");
  context.markBoundedList();
  assert.equal(activity.listeners.toggle.length, 1, "repeated measurements do not stack toggle listeners");

  list.scrollHeight = 300;
  toggles[0].listener();
  assert.equal(list.getAttribute("tabindex"), null, "the toggle re-measured the collapsed list");
});

test("a repeated measurement writes the list's region attributes only on change", () => {
  // Scroll re-measures on every frame of a scroll gesture; rewriting the same tabindex and
  // aria-describedby values there is pointless attribute churn. Write only transitions.
  const activity = new Element("section");
  activity.id = "workspace-events";
  const wrapper = new Element("div");
  wrapper.className = "workspace-event-scroll";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  list.hidden = false;
  list.scrollHeight = 1000;
  list.clientHeight = 300;
  list.scrollTop = 0;
  wrapper.append(list);
  activity.append(wrapper);
  const note = new Element("p");
  note.className = "workspace-note";
  note.id = "workspace-bounded";
  note.hidden = false;
  activity.append(note);

  const byId = (id) => activity.children.find((child) => child.id === id) ?? null;
  const context = vm.createContext({ activity, byId, document: { createElement: (tag) => new Element(tag), getElementById: byId } });
  vm.runInNewContext(helperSource, context, { filename: sourceUrl.pathname });

  context.markBoundedList();
  assert.equal(list.getAttribute("tabindex"), "0");
  assert.equal(list.getAttribute("aria-describedby"), "workspace-bounded");
  const settled = list.attributeWrites;
  assert.ok(settled >= 2, "the first measurement writes the region's attributes");

  // Same geometry and visible note: every later frame is a no-op, including scroll-only frames.
  list.scrollTop = 120;
  for (let frame = 0; frame < 5; frame += 1) context.markBoundedList();
  assert.equal(list.attributeWrites, settled, "unchanged region attributes are not rewritten per frame");

  // A real transition still writes: the rows fit, so only the Tab stop changes.
  list.scrollHeight = 300;
  list.scrollTop = 0;
  context.markBoundedList();
  assert.equal(list.attributeWrites, settled + 1, "the Tab stop transition writes exactly once");
  assert.equal(list.getAttribute("tabindex"), null);
  assert.equal(list.getAttribute("aria-describedby"), "workspace-bounded", "the description did not transition");

  // Hiding the note transitions the description, and only it.
  note.hidden = true;
  const beforeHide = list.attributeWrites;
  context.markBoundedList();
  assert.equal(list.attributeWrites, beforeHide + 1, "the description transition writes exactly once");
  assert.equal(list.getAttribute("aria-describedby"), null);
});

test("a readable poll after an unreadable load creates the counts row SSR omitted", () => {
  const page = workspace();
  page.render(unreadableSnapshot());
  assert.equal(page.activity.querySelector(".workspace-counts"), null, "the unreadable SSR page has no counts row");

  page.render(workspaceSnapshot({ counts: { calls: 1, failures: 0, refusals: 0 } }));
  const counts = page.activity.querySelector(".workspace-counts");
  assert.ok(counts, "a readable poll must create the counts row the unreadable page never rendered");
  assert.equal(counts.tagName, "P");
  assert.equal(counts.className, "workspace-counts");
  assert.equal(counts.parent, page.activity);
  assert.equal(counts.hidden, false, "a readable snapshot shows its counts");
  assert.deepEqual(countsText(counts), ["1 call", "0 failures", "0 refused"]);

  // The next readable poll updates the retained row instead of creating a second one.
  page.render(workspaceSnapshot({ counts: { calls: 2, failures: 1, refusals: 0 } }));
  assert.equal(page.activity.querySelectorAll(".workspace-counts").length, 1);
  assert.deepEqual(countsText(page.activity.querySelector(".workspace-counts")), ["2 calls", "1 failures", "0 refused"]);
});

test("the created counts row takes SSR's place above the state region, before the End button", () => {
  // SSR omits p.workspace-counts on an unreadable page, so a later readable empty poll must create
  // the row in SSR's new order: counts above the state region and above the End button. An append-
  // at-end insertion would land under the created note, list and controls again.
  const page = ssrWorkspace({ region: "unreadable" });
  page.render(unreadableSnapshot());
  page.render(workspaceSnapshot({ events: [], counts: { calls: 0, failures: 0, refusals: 0 }, selected_session: "session-a" }));

  const counts = page.activity.querySelector(".workspace-counts");
  assert.ok(counts, "a readable poll must create the counts row");
  const order = page.activity.children;
  const empty = order.find((child) => child.id === "workspace-empty");
  assert.ok(empty, "the readable empty poll creates the empty note");
  assert.ok(order.indexOf(counts) < order.indexOf(empty), "the counts row precedes the empty note, as SSR renders it");
  assert.ok(order.indexOf(counts) < order.indexOf(page.end), "the created row sits above the End button");
  assert.ok(order.indexOf(empty) < order.indexOf(page.end), "the state region stays above the End button");
  assert.equal(empty.hidden, false, "the readable empty state shows its scope note");
});

test("the created counts row lands above the missing-Session alert and the End button", () => {
  // The missing-Session alert is also a p.workspace-note, but SSR now renders it BELOW the list with
  // the rest of the explanation; the counts row belongs above it. Anchoring on "any .workspace-note"
  // would drop the row below the alert, so this state pins the anchor to the state region.
  const page = ssrWorkspace({ alert: true, region: "unreadable" });
  page.render(unreadableSnapshot({ missing_session: true, selected_session: null }));
  page.render(workspaceSnapshot({ missing_session: true, selected_session: null, counts: { calls: 1, failures: 0, refusals: 0 } }));

  const counts = page.activity.querySelector(".workspace-counts");
  assert.ok(counts, "a readable poll must create the counts row");
  const order = page.activity.children;
  const alert = order.find((child) => child.attributes.role === "alert");
  assert.ok(alert, "the missing-Session alert is rendered");
  assert.ok(order.indexOf(alert) < order.indexOf(page.end), "SSR puts the alert before the End button");
  assert.ok(order.indexOf(counts) < order.indexOf(alert), "the created row must stay above the alert");
  assert.ok(order.indexOf(counts) < order.indexOf(page.end), "the created row sits above the End button");
  const unreadable = order.find((child) => child.id === "workspace-unreadable");
  assert.ok(unreadable, "the unreadable state region is rendered");
  assert.ok(order.indexOf(counts) < order.indexOf(unreadable), "the counts row precedes the SSR state region");
});

test("the created counts row precedes the list even without a scroll wrapper", () => {
  // Defensive case for a partially mutated DOM with no scroll wrapper: the bare list is still a
  // valid SSR follower, so the row takes its place instead of being appended below the operations.
  const activity = new Element("section");
  activity.id = "workspace-events";
  const header = new Element("header");
  header.className = "workspace-pane-head";
  const bar = new Element("div");
  bar.className = "workspace-session-bar";
  const end = new Element("button");
  end.id = "session-end";
  const list = new Element("ol");
  list.className = "workspace-event-list";
  list.id = "workspace-event-list";
  activity.append(header, bar, end, list);

  const page = createPage(activity);
  page.render(workspaceSnapshot({ counts: { calls: 1, failures: 0, refusals: 0 } }));
  const counts = activity.querySelector(".workspace-counts");
  assert.ok(counts, "a readable poll must create the counts row");
  assert.equal(activity.children.indexOf(counts), activity.children.indexOf(end) + 1);
});

test("an unreadable snapshot hides the counts row but retains it", () => {
  const page = workspace([countsElement(3, 2, 1)]);
  const counts = page.activity.querySelector(".workspace-counts");
  page.render(workspaceSnapshot({ counts: { calls: 3, failures: 2, refusals: 1 } }));
  assert.equal(counts.hidden, false);

  page.render(unreadableSnapshot());
  assert.equal(counts.hidden, true, "an unreadable audit hides the row instead of printing zeros");
  assert.equal(page.activity.querySelector(".workspace-counts"), counts, "the hidden row is retained, not removed");
  assert.deepEqual(countsText(counts), ["3 calls", "2 failures", "1 refused"], "hidden counts keep their last readable facts");
});

test("a readable snapshot after an unreadable one shows the retained counts row again", () => {
  const page = workspace([countsElement(1, 0, 0)]);
  const counts = page.activity.querySelector(".workspace-counts");
  page.render(workspaceSnapshot({ counts: { calls: 1, failures: 0, refusals: 0 } }));
  assert.equal(counts.hidden, false);

  page.render(unreadableSnapshot());
  assert.equal(counts.hidden, true);

  page.render(workspaceSnapshot({ counts: { calls: 2, failures: 1, refusals: 0 } }));
  assert.equal(page.activity.querySelector(".workspace-counts"), counts, "recovery reuses the retained row");
  assert.equal(counts.hidden, false, "recovery shows the row again");
  assert.deepEqual(countsText(counts), ["2 calls", "1 failures", "0 refused"], "recovery refreshes the counts");
});

test("an unreadable snapshot never creates a counts row", () => {
  const page = workspace();
  page.render(unreadableSnapshot());
  assert.equal(page.activity.querySelector(".workspace-counts"), null, "unknown must not be displayed as a zeroed row");

  page.render(unreadableSnapshot());
  assert.equal(page.activity.querySelector(".workspace-counts"), null, "a repeated unreadable poll still creates nothing");
});

test("the bounds note states the window count and the rendered page from the same snapshot", () => {
  const page = ssrWorkspace({ region: "scroll" });
  page.render(workspaceSnapshot({
    events: Array.from({ length: 50 }, (_, index) => event(index + 1)),
    counts: { calls: 100, failures: 0, refusals: 0 },
    truncated: true,
  }));

  const order = page.activity.children;
  const counts = page.activity.querySelector(".workspace-counts");
  const note = order.find((child) => child.id === "workspace-bounded");
  const scroll = page.activity.querySelector(".workspace-event-scroll");
  assert.ok(note && !note.hidden, "the poll creates the visible bounds note");
  assert.equal(note.textContent, "Newest 50 of 100 calls in this window.");
  assert.ok(order.indexOf(counts) < order.indexOf(note), "the note follows the counts it explains");
  assert.ok(order.indexOf(note) < order.indexOf(scroll), "the note precedes the operations");
  assert.equal(scroll.querySelector(".workspace-event-list").children.length, 50, "the rendered page is bounded at 50 rows");

  // The next 1s poll rewrites the same note from its own snapshot: no duplicated note, no drift.
  page.render(workspaceSnapshot({
    events: [event(1), event(2)],
    counts: { calls: 2, failures: 0, refusals: 0 },
    truncated: true,
  }));
  assert.equal(note.textContent, "2 calls in this window.");
  assert.equal(order.filter((child) => child.id === "workspace-bounded").length, 1, "the note is reused, not duplicated");

  // An unbounded poll hides the note but keeps the row for a later bounded snapshot.
  page.render(workspaceSnapshot({ events: [event(1)], counts: { calls: 2, failures: 0, refusals: 0 }, truncated: false }));
  assert.equal(note.hidden, true, "the note hides when the window is no longer bounded");
});

test("an empty note is shown only when the window recorded no calls", () => {
  const page = ssrWorkspace({ region: "scroll" });
  // A positive count with zero rendered rows is an inconsistent snapshot: keep the list in the DOM
  // and explain the bounds rather than claiming the whole device recorded nothing.
  page.render(workspaceSnapshot({
    events: [],
    counts: { calls: 7, failures: 0, refusals: 0 },
    truncated: true,
  }));
  assert.equal(page.activity.children.some((child) => child.id === "workspace-empty"), false);
  assert.ok(page.activity.querySelector(".workspace-event-list"), "the list still renders with zero rows");
  const note = page.activity.children.find((child) => child.id === "workspace-bounded");
  assert.equal(note.textContent, "Newest 0 of 7 calls in this window.");

  // A consistent empty window still shows the quiet scope note, and no bounded explanation.
  page.render(workspaceSnapshot({
    events: [],
    counts: { calls: 0, failures: 0, refusals: 0 },
    truncated: false,
  }));
  const empty = page.activity.children.find((child) => child.id === "workspace-empty");
  assert.ok(empty && !empty.hidden, "a zero-call window still shows the empty note");
  assert.equal(empty.textContent, "No steps match these filters.");
});

test("a live target-list render never overwrites an Address the operator has edited", () => {
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  assert.equal(page.address.value, "https://a.test", "an untouched field prefills the selected tab's URL");

  page.address.value = "https://typed.test";
  guard.markAddressEdited();
  page.renderTargets();
  assert.equal(page.address.value, "https://typed.test", "a live render must not replace pending operator input");
  assert.equal(page.context.selectedTarget, "target-a", "the renderer still keeps the selected tab");

  // A successful submission consumes the edit, so tracking resumes on the next live render.
  guard.releaseAddress(guard.editSequence());
  page.renderTargets();
  assert.equal(page.address.value, "https://a.test", "after a successful submission the field tracks the selected tab again");
});

test("an untouched Address prefills the tab the operator switches to", () => {
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  assert.equal(page.address.value, "https://a.test");

  guard.selectTarget("target-b");
  assert.equal(page.context.selectedTarget, "target-b", "the tab switch selects the new target");
  assert.equal(page.address.value, "https://b.test", "an untouched field prefills the tab the operator switched to");
});

test("a dirty Address survives a tab switch and only a submission re-syncs it", () => {
  // A dirty field keeps the operator's text until the text is submitted: silently replacing it on a
  // tab switch would discard an edit the operator can still see and act on.
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  page.address.value = "https://typed.test";
  guard.markAddressEdited();

  guard.selectTarget("target-b");
  assert.equal(page.context.selectedTarget, "target-b");
  assert.equal(page.address.value, "https://typed.test", "a tab switch must not silently discard pending operator input");

  // Blur is not a release. A click on Open/Navigate blurs the field before the click handler reads
  // it, so clearing the guard on blur would let a live render replace the URL about to be submitted.
  guard.focusAddress();
  guard.blurAddress();
  assert.equal(page.address.value, "https://typed.test", "leaving the field keeps the edit for the submit handler");

  guard.releaseAddress(guard.editSequence());
  page.renderTargets();
  assert.equal(page.address.value, "https://b.test", "a successful submission re-syncs the field to the selected tab");
});

test("a focused Address is not rewritten until it blurs without edits", () => {
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  assert.equal(page.address.value, "https://a.test");

  guard.focusAddress();
  page.renderTargets("target-b");
  assert.equal(page.context.selectedTarget, "target-b", "the live render can still change the selected target");
  assert.equal(page.address.value, "https://a.test", "a focused field is not rewritten under the operator's caret");

  guard.blurAddress();
  assert.equal(page.address.value, "https://b.test", "an unedited field catches up with the selection when it blurs");
});

test("a failed submission leaves the Address edited and a later live render keeps it", async () => {
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  page.address.value = "https://typed.test";
  guard.markAddressEdited();
  page.context.call = async () => { throw new Error("controlled failure"); };

  const result = await guard.submitNavigate("https://typed.test");
  assert.equal(result, false, "the failed action reports failure instead of success");
  assert.match(page.context.browserStatus.textContent, /Browser action failed: controlled failure/);
  assert.equal(page.context.addressDirty, true, "a failed request leaves the edited field dirty");
  assert.match(page.context.addressHint.textContent, /edited/i, "a failed request keeps the edit announced");
  page.renderTargets();
  assert.equal(page.address.value, "https://typed.test", "a later live render must not overwrite the failed edit");
});

test("an older submission success cannot release an Address edit typed after it was sent", async () => {
  // The release token is the edit sequence, not the text: an older success must not hand a newer edit
  // to the next prefill even when the newer edit trims to exactly the submitted text.
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  page.address.value = "https://first.test";
  guard.markAddressEdited();

  let settle;
  page.context.call = () => new Promise((resolve) => { settle = () => resolve({ target: "target-a" }); });
  const pending = guard.submitNavigate("https://first.test");
  await new Promise((resolve) => setImmediate(resolve));
  page.address.value = " https://first.test ";
  guard.markAddressEdited();
  settle();
  await pending;

  assert.equal(page.context.addressDirty, true, "an older success must not release the newer edit");
  page.renderTargets();
  assert.equal(page.address.value, " https://first.test ", "a live render still keeps the newer edit");
});

test("clearing the Address releases the guard and a blur re-syncs it to the selected tab", () => {
  // An emptied field has no pending input worth protecting, and the submit handlers ignore empty
  // values, so leaving it dirty would lock it out of tracking the selected tab forever.
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  assert.equal(page.address.value, "https://a.test");
  page.address.value = "https://typed.test";
  guard.markAddressEdited();
  guard.focusAddress();

  page.address.value = "";
  guard.markAddressEdited();
  assert.equal(page.context.addressDirty, false, "an empty edit leaves nothing pending");
  assert.equal(page.context.addressHint.textContent, "", "an empty edit clears the pending-edit cue");
  page.renderTargets();
  assert.equal(page.address.value, "", "a live render must not fight the operator in the focused field");

  guard.blurAddress();
  assert.equal(page.address.value, "https://a.test", "blurring the released field re-syncs it to the selected tab");

  page.address.value = "   ";
  guard.markAddressEdited();
  assert.equal(page.context.addressDirty, false, "a whitespace-only edit also leaves nothing pending");
});

test("the Address cue writes only on clean/dirty transitions, not every keystroke", () => {
  const page = browserPage();
  const guard = page.guard();
  let writes = 0;
  const hint = { text: "", get textContent() { return this.text; }, set textContent(value) { writes += 1; this.text = value; } };
  page.context.addressHint = hint;

  page.address.value = "h";
  guard.markAddressEdited();
  assert.equal(writes, 1, "the clean-to-dirty transition fills the cue once");
  page.address.value = "ht";
  guard.markAddressEdited();
  page.address.value = "https://typed.test";
  guard.markAddressEdited();
  assert.equal(writes, 1, "dirty-to-dirty keystrokes do not rewrite the live region");

  guard.releaseAddress(guard.editSequence());
  assert.equal(writes, 2, "the dirty-to-clean transition clears the cue once");
  assert.equal(hint.textContent, "");
});

test("the Address guard announces a manual edit and clears the announcement when released", () => {
  const page = browserPage();
  const guard = page.guard();
  page.renderTargets();
  assert.equal(page.context.addressHint.textContent, "", "an untouched field has no cue");

  page.address.value = "https://typed.test";
  guard.markAddressEdited();
  assert.match(page.context.addressHint.textContent, /edited/i, "a manual edit is announced");
  page.renderTargets();
  assert.match(page.context.addressHint.textContent, /edited/i, "the cue stays while the edit is pending");
  guard.focusAddress();
  guard.blurAddress();
  assert.match(page.context.addressHint.textContent, /edited/i, "blur does not clear the pending-edit cue");

  guard.releaseAddress(guard.editSequence());
  assert.equal(page.context.addressHint.textContent, "", "a released edit clears the cue");
});

test("Address edits are marked by operator events and released only by submission successes", () => {
  assert.match(source, /address\?\.addEventListener\("input", markAddressEdited\)/);
  assert.match(source, /address\?\.addEventListener\("focus", focusAddress\)/);
  assert.match(source, /address\?\.addEventListener\("blur", blurAddress\)/);
  assert.match(source, /const addressHint = byId\("browser-address-hint"\)/, "the guard fills SSR's described hint");

  const switchHandler = source.slice(
    source.indexOf('targetSelect?.addEventListener("change"'),
    source.indexOf('byId("browser-open")'),
  );
  assert.match(switchHandler, /selectTarget\(targetSelect\.value\)/, "a tab switch goes through the guarded prefill");

  const openHandler = source.slice(source.indexOf('byId("browser-open")'), source.indexOf('byId("browser-navigate")'));
  assert.match(openHandler, /submitOpen\(url\)/, "the Open button submits through the releasing action");
  const navigateHandler = source.slice(source.indexOf('byId("browser-navigate")'), source.indexOf('byId("browser-close")'));
  assert.match(navigateHandler, /submitNavigate\(url\)/, "the Navigate button submits through the releasing action");

  const openSubmit = source.slice(source.indexOf("function submitOpen("), source.indexOf("function submitNavigate("));
  assert.match(openSubmit, /const edit = addressEditSequence;/, "Open captures the edit it sends");
  assert.match(openSubmit, /releaseAddress\(edit\);/, "Open releases only the edit it sent");
  const navigateSubmit = source.slice(source.indexOf("function submitNavigate("), source.indexOf("async function pollWorkspace("));
  assert.match(navigateSubmit, /const edit = addressEditSequence;/, "Navigate captures the edit it sends");
  assert.match(navigateSubmit, /releaseAddress\(edit\);/, "Navigate releases only the edit it sent");
});

const FILES_ROOT = {
  root: "workspace",
  path: "",
  entries: [
    { name: "README.md", kind: "file", len: 12 },
    { name: "docs", kind: "directory", len: 0 },
    { name: "workspace-link", kind: "other", len: 0 },
  ],
  truncated: false,
};

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

// The Files lifecycle runs in the same VM as the production workspace helpers. Only fetch is doubled:
// call(), token headers, timeout setup, path validation, rendering, and view switches are real code.
function filesPage(responses = [FILES_ROOT], { preview = false } = {}) {
  const callStart = source.indexOf("  function panelToken(");
  const callEnd = source.indexOf("  function statusLabel(", callStart);
  const filesConstantsStart = source.indexOf("  const WORKSPACE_POLL_MS");
  const filesConstantsEnd = source.indexOf("  const byId", filesConstantsStart);
  const filesStart = source.indexOf("  function normalizedFilesPath(", callEnd);
  const viewStart = source.indexOf("  function showView(", filesStart);
  const viewEnd = source.indexOf("  function browserAction(", viewStart);
  const retryStart = source.indexOf('  filesRetry?.addEventListener("click"');
  const retryEnd = source.indexOf("  targetSelect?.addEventListener", retryStart);
  assert.ok(callStart >= 0 && callEnd > callStart, "the panel call boundary must be extractable");
  assert.ok(filesConstantsStart >= 0 && filesConstantsEnd > filesConstantsStart,
    "the Files bounds and refusal vocabulary must be extractable");
  assert.ok(filesStart >= 0 && viewStart > filesStart && viewEnd > viewStart,
    "the Files fetch/render lifecycle must exist before these behavior tests can pass");
  assert.ok(retryStart >= 0 && retryEnd > retryStart, "the Files Retry control must be wired to the lifecycle");
  if (preview) {
    const previewStart = source.indexOf("  function filesPreviewUrl(");
    const previewEnd = source.indexOf("  function showView(", previewStart);
    assert.ok(previewStart >= 0 && previewEnd > previewStart,
      "the Files preview lifecycle must be extractable before the tab switcher");
  }

  const activity = new Element("section");
  activity.id = "workspace-events";
  const tabs = ["terminal", "browser", "files"].map((view) => {
    const tab = new Element("button");
    tab.dataset.view = view;
    tab.disabled = false;
    tab.setAttribute("aria-selected", String(view === "terminal"));
    return tab;
  });
  const terminalPane = new Element("section");
  terminalPane.id = "terminal-pane";
  const browserPane = new Element("section");
  browserPane.id = "browser-pane";
  browserPane.hidden = true;
  const filesPane = new Element("section");
  filesPane.id = "files-pane";
  filesPane.hidden = true;
  const breadcrumbs = new Element("nav");
  breadcrumbs.id = "files-breadcrumbs";
  const status = new Element("p");
  status.id = "files-status";
  const retry = new Element("button");
  retry.id = "files-retry";
  retry.hidden = true;
  const list = new Element("ul");
  list.id = "files-list";
  list.hidden = true;
  const previewPane = new Element("section");
  previewPane.id = "files-preview-pane";
  previewPane.hidden = true;
  const previewStatus = new Element("p");
  previewStatus.id = "files-preview-status";
  previewStatus.dataset.state = "loading";
  previewStatus.textContent = "Loading workspace preview…";
  const previewClose = new Element("button");
  previewClose.id = "files-preview-close";
  previewClose.hidden = true;
  const previewText = new Element("pre");
  previewText.id = "files-preview-text";
  activity.append(...tabs, terminalPane, browserPane, filesPane);
  filesPane.append(breadcrumbs, status, retry, list, previewPane);
  previewPane.append(previewStatus, previewClose, previewText);
  const diffPane = new Element("section");
  diffPane.id = "file-diff-pane";
  diffPane.hidden = true;
  const diffStatus = new Element("p");
  diffStatus.id = "file-diff-status";
  diffStatus.dataset.state = "loading";
  diffStatus.textContent = "Loading workspace diff…";
  const diffClose = new Element("button");
  diffClose.id = "file-diff-close";
  diffClose.hidden = true;
  const diffText = new Element("pre");
  diffText.id = "file-diff-text";
  filesPane.append(diffPane);
  diffPane.append(diffStatus, diffClose, diffText);

  const page = createPage(activity);
  page.context.document.activeElement = null;
  status.focus = () => { page.context.document.activeElement = status; };
  const requests = [];
  Object.assign(page.context, {
    tokenMeta: { content: "fixture-panel-token" },
    AbortController,
    window: {
      setTimeout,
      clearTimeout,
      dispatchEvent: () => {},
    },
    Event,
    fetch: async (path, options = {}) => {
      requests.push({ path, headers: { ...(options.headers || {}) } });
      assert.ok(responses.length, `unexpected Files request: ${path}`);
      const next = responses.shift();
      const answer = typeof next === "function" ? next(path, options) : next;
      const value = await answer;
      if (value instanceof Error) throw value;
      const statusCode = value.status ?? 200;
      return {
        ok: statusCode >= 200 && statusCode < 300,
        status: statusCode,
        json: async () => value.body ?? value,
      };
    },
    tabs,
    terminalPane,
    browserPane,
    filesPane,
    filesBreadcrumbs: breadcrumbs,
    filesStatus: status,
    filesRetry: retry,
    filesList: list,
    filesPreviewPane: previewPane,
    filesPreviewStatus: previewStatus,
    filesPreviewClose: previewClose,
    filesPreviewText: previewText,
    fileDiffPane: diffPane,
    fileDiffStatus: diffStatus,
    fileDiffText: diffText,
    fileDiffClose: diffClose,
    diffGeneration: 0,
    diffButton: null,
    lastGoodDiff: null,
    previewGeneration: 0,
    previewButton: null,
    filesVisible: false,
    filesPath: "",
    filesPendingPath: "",
    filesGeneration: 0,
    currentView: "terminal",
    browserVisible: false,
    opsPane: new Element("section"),
    opsVisible: false,
    opsGeneration: 0,
    opsFlight: 0,
    opsInFlight: false,
    opsTimer: null,
    refreshOps: () => {},
    selectedTarget: "",
    retired: false,
    setFollow: () => {},
    stopCast: () => {},
    listTargets: () => {},
  });
  const lifecycle = source.slice(callStart, callEnd)
    + "\n" + source.slice(filesConstantsStart, filesConstantsEnd)
    + "\n" + source.slice(filesStart, viewEnd)
    + "\n" + source.slice(retryStart, retryEnd)
    + "\nglobalThis.loadFiles = loadFiles;"
    + "\nglobalThis.renderFiles = renderFiles;"
    + "\nglobalThis.markFilesList = markFilesList;"
    + "\nglobalThis.loadPreview = typeof loadPreview === \"function\" ? loadPreview : undefined;"
    + "\nglobalThis.closePreview = typeof closePreview === \"function\" ? closePreview : undefined;"
    + "\nglobalThis.invalidatePreview = typeof invalidatePreview === \"function\" ? invalidatePreview : undefined;"
    + "\nglobalThis.filesPreviewUrl = typeof filesPreviewUrl === \"function\" ? filesPreviewUrl : undefined;"
    + "\nglobalThis.fetchDiff = typeof fetchDiff === \"function\" ? fetchDiff : undefined;"
    + "\nglobalThis.closeDiff = typeof closeDiff === \"function\" ? closeDiff : undefined;"
    + "\nglobalThis.invalidateDiff = typeof invalidateDiff === \"function\" ? invalidateDiff : undefined;"
    + "\nglobalThis.filesDiffUrl = typeof filesDiffUrl === \"function\" ? filesDiffUrl : undefined;"
    + "\nglobalThis.validFileDiff = typeof validFileDiff === \"function\" ? validFileDiff : undefined;";
  vm.runInNewContext(lifecycle, page.context, { filename: sourceUrl.pathname });
  if (preview) {
    const createElement = page.context.document.createElement;
    page.context.document.createElement = (tag) => {
      const element = createElement(tag);
      element.focus = () => { page.context.document.activeElement = element; };
      return element;
    };
  }

  const settle = async () => {
    await new Promise((resolve) => setImmediate(resolve));
    await new Promise((resolve) => setImmediate(resolve));
  };
  const click = (element) => {
    assert.ok(element?.listeners?.click?.length,
      `the Files control must have a real click listener: ${JSON.stringify({ path: element?.dataset?.path, listeners: element?.listeners })}`);
    element.listeners.click[0].listener({ target: element });
  };
  return {
    ...page,
    requests,
    settle,
    focus: (element) => { page.context.document.activeElement = element; },
    status,
    retry,
    list,
    breadcrumbs,
    filesPane,
    show: async () => { page.context.showView("files"); await settle(); },
    directory: (path) => click(list.querySelectorAll("button").find((button) => button.dataset.path === path)),
    crumb: (path) => click(breadcrumbs.querySelectorAll("button").find((button) => button.dataset.path === path)),
    retryListing: async () => { click(retry); await settle(); },
    previewButton: (path) => list.querySelectorAll("button").find((button) => button.dataset.path === path && button.id === "files-preview"),
    clickPreview: async (path) => {
      const button = list.querySelectorAll("button").find((candidate) => candidate.dataset.path === path && candidate.id === "files-preview");
      page.context.document.activeElement = button;
      click(button);
      await settle();
    },
    closePreview: async () => { click(previewClose); await settle(); },
    addDiffButton: (path, session) => {
      const button = page.context.document.createElement("button");
      button.id = "file-diff"; // duplicated per row by design; JS must select by data-path.
      button.className = "files-diff-button";
      button.dataset.path = path;
      button.dataset.session = session;
      button.focus = () => { page.context.document.activeElement = button; };
      activity.append(button);
      return button;
    },
    clickDiff: async (path, session) => {
      const button = activity.querySelectorAll(".files-diff-button").find((candidate) =>
        candidate.dataset.path === path && candidate.dataset.session === session);
      assert.ok(button, `a diff button for ${path}/${session} must exist`);
      assert.ok(activity.listeners?.click?.length,
        "the Files view must delegate diff clicks on the activity region");
      page.context.document.activeElement = button;
      activity.listeners.click[0].listener({ target: button });
      await settle();
    },
    closeDiff: async () => { click(diffClose); await settle(); },
    diffButtonFor: (path, session) => activity.querySelectorAll(".files-diff-button").find((candidate) =>
      candidate.dataset.path === path && candidate.dataset.session === session),
    previewPane,
    previewStatus,
    previewClose,
    previewText,
    diffPane,
    diffStatus,
    diffClose,
    diffText,
    rows: () => list.children.map((row) => ({
      name: row.querySelector(".files-name")?.textContent,
      kind: row.querySelector(".files-kind")?.textContent,
      len: row.querySelector(".files-length")?.textContent,
    })),
    crumbs: () => breadcrumbs.querySelectorAll("button").map((button) => ({
      label: button.textContent,
      path: button.dataset.path,
      current: button.getAttribute("aria-current"),
      disabled: button.disabled,
    })),
  };
}

function previewPage(responses) {
  return filesPage(responses, { preview: true });
}

test("Files opens through the tab and renders only the authenticated root listing fields", async () => {
  const page = filesPage([{
    ...FILES_ROOT,
    hostPath: "/tmp/private-workspace",
    entries: FILES_ROOT.entries.map((entry) => ({ ...entry,
      contents: "private file contents", target: "/tmp/private-target" })),
  }]);
  await page.show();

  assert.equal(page.context.currentView, "files");
  assert.equal(page.filesPane.hidden, false);
  assert.equal(page.context.terminalPane.hidden, true);
  assert.equal(page.context.browserPane.hidden, true);
  assert.deepEqual(page.requests, [{ path: "/api/panel/files", headers: { "x-summrise-panel": "fixture-panel-token" } }]);
  assert.equal(page.status.textContent, "3 entries in this directory.");
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.retry.hidden, true);
  assert.equal(page.list.hidden, false);
  assert.deepEqual(page.rows(), [
    { name: "README.md", kind: "File", len: "12 bytes" },
    { name: "docs", kind: "Directory", len: "—" },
    { name: "workspace-link", kind: "Other", len: "—" },
  ]);
  assert.deepEqual(page.crumbs(), [{ label: "workspace", path: "", current: "location", disabled: true }]);
  // One directory row navigates; the single file row exposes a Preview action. Other kinds expose no action.
  assert.equal(page.list.querySelectorAll("button").length, 2, "one directory action and one file preview action");
  assert.equal(page.list.querySelectorAll("button").find((button) => button.dataset.path === "docs").getAttribute("aria-label"), "Open directory docs");
  assert.doesNotMatch(page.filesPane.textContent, /private|hostPath|\/tmp|target/);
});

test("Files renders Unix-legal backslash-bearing file names", async () => {
  const name = "notes\\west.md";
  const page = filesPage([{
    root: "workspace", path: "", entries: [{ name, kind: "file", len: 12 }], truncated: false,
  }]);
  await page.show();
  assert.equal(page.status.dataset.state, "success");
  assert.deepEqual(page.rows(), [{ name, kind: "File", len: "12 bytes" }]);
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace"]);
});

test("Files requests Unix-legal backslash-bearing directories with an encoded path", async () => {
  const directory = "docs\\west";
  const page = filesPage([
    { root: "workspace", path: "", entries: [{ name: directory, kind: "directory", len: 0 }], truncated: false },
    { root: "workspace", path: directory, entries: [{ name: "guide.md", kind: "file", len: 24 }], truncated: false },
  ]);
  await page.show();
  assert.equal(page.status.dataset.state, "success", "the backslash-bearing root directory must render before navigation");
  await page.directory(directory);
  await page.settle();
  assert.equal(page.requests[1].path, "/api/panel/files?path=docs%5Cwest");
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.filesPane.dataset.path, directory);
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace", directory]);
  assert.deepEqual(page.rows(), [{ name: "guide.md", kind: "File", len: "24 bytes" }]);
});

test("Files loads subdirectories with encoded relative paths and breadcrumbs return to verified parents", async () => {
  const page = filesPage([
    FILES_ROOT,
    { root: "workspace", path: "docs", entries: [{ name: "nested", kind: "directory", len: 0 }], truncated: false },
    { root: "workspace", path: "docs/nested", entries: [{ name: "guide.md", kind: "file", len: 24 }], truncated: false },
    { root: "workspace", path: "docs", entries: [{ name: "nested", kind: "directory", len: 0 }], truncated: false },
    FILES_ROOT,
  ]);
  await page.show();
  await page.directory("docs");
  await page.settle();
  assert.equal(page.requests[1].path, "/api/panel/files?path=docs");
  assert.deepEqual(page.crumbs(), [
    { label: "workspace", path: "", current: null, disabled: false },
    { label: "docs", path: "docs", current: "location", disabled: true },
  ]);

  await page.directory("docs/nested");
  await page.settle();
  assert.equal(page.requests[2].path, "/api/panel/files?path=docs%2Fnested");
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace", "docs", "nested"]);
  assert.deepEqual(page.rows(), [{ name: "guide.md", kind: "File", len: "24 bytes" }]);

  await page.crumb("docs");
  await page.settle();
  assert.equal(page.requests[3].path, "/api/panel/files?path=docs");
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace", "docs"]);
  await page.crumb("");
  await page.settle();
  assert.equal(page.requests[4].path, "/api/panel/files");
  assert.deepEqual(page.rows(), [
    { name: "README.md", kind: "File", len: "12 bytes" },
    { name: "docs", kind: "Directory", len: "—" },
    { name: "workspace-link", kind: "Other", len: "—" },
  ]);
});

test("Files distinguishes loading from a successfully empty directory", async () => {
  const pending = deferred();
  const page = filesPage([pending.promise]);
  page.context.showView("files");
  await page.settle();
  assert.equal(page.status.textContent, "Loading workspace files…");
  assert.equal(page.status.dataset.state, "loading");
  assert.equal(page.list.hidden, true);
  assert.equal(page.retry.hidden, true);

  pending.resolve({ root: "workspace", path: "", entries: [], truncated: false });
  await page.settle();
  assert.equal(page.status.textContent, "This directory is empty.");
  assert.equal(page.status.dataset.state, "empty");
  assert.deepEqual(page.rows(), []);
  assert.equal(page.retry.hidden, true);
});

test("Files refusal is fixed and safe, and Retry repeats the unverified relative path", async () => {
  const page = filesPage([
    FILES_ROOT,
    { status: 404, body: { error: "not_found", detail: "/tmp/private-workspace/missing" } },
    { root: "workspace", path: "docs", entries: [{ name: "guide.md", kind: "file", len: 24 }], truncated: false },
  ]);
  await page.show();
  await page.directory("docs");
  await page.settle();
  assert.equal(page.status.textContent, "Files refused: the workspace has no such directory.");
  assert.equal(page.status.dataset.state, "refused");
  assert.equal(page.retry.hidden, false);
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace"], "a refused path never becomes a successful breadcrumb");
  assert.doesNotMatch(page.filesPane.textContent, /private|\/tmp/);

  await page.retryListing();
  assert.equal(page.requests[2].path, "/api/panel/files?path=docs");
  assert.equal(page.status.dataset.state, "success");
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace", "docs"]);
  assert.equal(page.retry.hidden, true);
});

test("Files authorization refusal is understandable without exposing token or host detail", async () => {
  const page = filesPage([
    { status: 403, body: { error: "unauthorized", detail: "/tmp/private-panel-token" } },
    FILES_ROOT,
  ]);
  await page.show();
  assert.equal(page.status.textContent, "Files refused: panel authorization was not accepted.");
  assert.equal(page.status.dataset.state, "refused");
  assert.doesNotMatch(page.filesPane.textContent, /token|private|\/tmp/i);
  await page.retryListing();
  assert.equal(page.status.dataset.state, "success");
});

test("Files inherited refusal keys take the generic failed-state path", async () => {
  for (const code of ["constructor", "toString"]) {
    const page = filesPage([{ status: 500, body: { error: code, detail: "/tmp/private-workspace" } }]);
    await page.show();
    assert.equal(page.status.dataset.state, "failed", code);
    assert.equal(page.status.textContent, "Files could not be loaded. Check the machine connection, then retry.", code);
    assert.equal(page.retry.hidden, false, code);
    assert.doesNotMatch(page.filesPane.textContent, /function|native code|constructor|tostring|private|\/tmp/i, code);
  }
});

test("Files rejects a valid-shaped listing echoed for a different requested path", async () => {
  const page = filesPage([
    FILES_ROOT,
    FILES_ROOT,
    { root: "workspace", path: "docs", entries: [{ name: "guide.md", kind: "file", len: 24 }], truncated: false },
  ]);
  await page.show();
  await page.directory("docs");
  await page.settle();

  assert.equal(page.status.dataset.state, "failed");
  assert.equal(page.status.textContent, "Files could not be loaded: the device returned an invalid listing.");
  assert.equal(page.filesPane.dataset.path, "");
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace"]);
  assert.deepEqual(page.rows(), []);
  assert.equal(page.retry.hidden, false);

  await page.retryListing();
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.filesPane.dataset.path, "docs");
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace", "docs"]);
  assert.deepEqual(page.rows(), [{ name: "guide.md", kind: "File", len: "24 bytes" }]);
});

test("Files transport and invalid-listing failures stay distinct from refusals and expose Retry", async () => {
  const page = filesPage([
    new Error("controlled failure at /tmp/private-workspace"),
    { root: "shared", path: "", entries: [], truncated: false },
    { ...FILES_ROOT, truncated: true },
    { ...FILES_ROOT, entries: Array.from({ length: 1001 }, (_, index) => ({ name: `file-${index}`, kind: "file", len: 0 })) },
    FILES_ROOT,
  ]);
  await page.show();
  assert.equal(page.status.textContent, "Files could not be loaded. Check the machine connection, then retry.");
  assert.equal(page.status.dataset.state, "failed");
  assert.equal(page.retry.hidden, false);
  assert.deepEqual(page.rows(), []);
  assert.doesNotMatch(page.filesPane.textContent, /controlled|\/tmp|private/);

  await page.retryListing();
  assert.equal(page.status.textContent, "Files could not be loaded: the device returned an invalid listing.");
  assert.equal(page.status.dataset.state, "failed");
  await page.retryListing();
  assert.match(page.status.textContent, /invalid listing/);
  await page.retryListing();
  assert.match(page.status.textContent, /invalid listing/);
  await page.retryListing();
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.list.children.length, 3);
});

test("Files list is a keyboard scroll stop only while it clips", async () => {
  const page = filesPage();
  await page.show();
  assert.equal(typeof page.context.markFilesList, "function", "the Files list must expose its measured keyboard policy");
  page.list.scrollHeight = 1_000;
  page.list.clientHeight = 300;
  page.context.markFilesList();
  assert.equal(page.list.getAttribute("tabindex"), "0");

  page.list.scrollHeight = 300;
  page.context.markFilesList();
  assert.equal(page.list.getAttribute("tabindex"), null, "a fitting list is not an extra Tab stop");

  page.list.scrollHeight = 1_000;
  page.list.hidden = true;
  page.context.markFilesList();
  assert.equal(page.list.getAttribute("tabindex"), null, "a hidden list is not focusable");
});

test("Files keeps keyboard focus on its stable status through navigation and Retry states", async () => {
  const pendingDocs = deferred();
  const docs = { root: "workspace", path: "docs", entries: [{ name: "guide.md", kind: "file", len: 24 }], truncated: false };
  const page = filesPage([
    FILES_ROOT,
    pendingDocs.promise,
    FILES_ROOT,
    { status: 400, body: { error: "bad_path", detail: "/tmp/private-workspace/docs" } },
    docs,
    FILES_ROOT,
    new Error("controlled failure at /tmp/private-workspace"),
    docs,
  ]);
  await page.show();

  page.focus(page.list.querySelectorAll("button").find((button) => button.dataset.path === "docs"));
  page.directory("docs");
  await page.settle();
  assert.equal(page.status.dataset.state, "loading");
  assert.equal(page.context.document.activeElement, page.status, "loading retires the focused directory button safely");
  pendingDocs.resolve(docs);
  await page.settle();
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.context.document.activeElement, page.status, "success keeps focus after breadcrumbs and rows are replaced");

  page.focus(page.breadcrumbs.querySelectorAll("button").find((button) => button.dataset.path === ""));
  page.crumb("");
  await page.settle();
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.context.document.activeElement, page.status, "breadcrumb navigation keeps a stable focus target");

  page.focus(page.list.querySelectorAll("button").find((button) => button.dataset.path === "docs"));
  page.directory("docs");
  await page.settle();
  assert.equal(page.status.dataset.state, "refused");
  assert.equal(page.context.document.activeElement, page.status, "refusal keeps focus when rows are cleared");
  page.focus(page.retry);
  await page.retryListing();
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.context.document.activeElement, page.status, "Retry success keeps focus after Retry is hidden");

  page.focus(page.breadcrumbs.querySelectorAll("button").find((button) => button.dataset.path === ""));
  page.crumb("");
  await page.settle();
  page.focus(page.list.querySelectorAll("button").find((button) => button.dataset.path === "docs"));
  page.directory("docs");
  await page.settle();
  assert.equal(page.status.dataset.state, "failed");
  assert.equal(page.context.document.activeElement, page.status, "failure keeps focus when rows are cleared");
  page.focus(page.retry);
  await page.retryListing();
  assert.equal(page.status.dataset.state, "success");
  assert.equal(page.context.document.activeElement, page.status, "failed-state Retry recovers without losing focus");
});

test("Files retires stale responses after newer navigation and after the pane is hidden", async () => {
  const oldRoot = deferred();
  const docs = deferred();
  const nested = deferred();
  const page = filesPage([oldRoot.promise, docs.promise, nested.promise]);
  page.context.showView("files");
  await page.settle();
  const docsRequest = page.context.loadFiles("docs");
  await page.settle();
  docs.resolve({ root: "workspace", path: "docs", entries: [{ name: "guide.md", kind: "file", len: 24 }], truncated: false });
  await docsRequest;
  await page.settle();
  oldRoot.resolve(FILES_ROOT);
  await page.settle();
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace", "docs"]);
  assert.deepEqual(page.rows(), [{ name: "guide.md", kind: "File", len: "24 bytes" }]);

  const nestedRequest = page.context.loadFiles("docs/nested");
  page.context.showView("terminal");
  nested.resolve({ root: "workspace", path: "docs/nested", entries: [], truncated: false });
  await nestedRequest;
  await page.settle();
  assert.equal(page.context.currentView, "terminal");
  assert.deepEqual(page.crumbs().map((crumb) => crumb.label), ["workspace", "docs"]);
  assert.equal(page.status.textContent, "Loading workspace files…", "a late empty response must not replace the retired request");
  assert.deepEqual(page.rows(), []);
});

test("Operations renders only bounded row facts with honest status and explicit empty states", () => {
  const page = workspace();
  const view = {
    schema_version: 1,
    session: "session-a",
    machine_work: false,
    missing_session: false,
    truncated: false,
    operations: [
      { id: 3, at_ms: 1_700_000_003_000, time: "10:00:03", tool: "screen.capture", group: "screen", summary: "Captured the screen", status: "refused", session: "session-a", txn: "txn-a", outcome: "denied by the gate", key: "boot-a:3" },
      { id: 2, at_ms: 1_700_000_002_000, time: "10:00:02", tool: "runs.exec", group: "runs", summary: "Ran a command", status: "running", session: "session-a", txn: "txn-a", outcome: "", key: "boot-a:2" },
      { id: 1, at_ms: 1_700_000_001_000, time: "10:00:01", tool: "plugin.inspect", group: "other", summary: "plugin.inspect", status: "unknown", session: null, txn: null, outcome: "", key: "boot-a:1" },
    ],
  };

  page.renderOps(view);
  const rows = page.opsList.querySelectorAll(".ops-row");
  assert.deepEqual(rows.map((row) => row.dataset.opId), ["3", "2", "1"]);
  assert.deepEqual(rows.map((row) => row.dataset.status), ["refused", "running", "unknown"]);
  assert.deepEqual(rows.map((row) => row.querySelector(".chip").textContent), ["Refused", "Working", "Unknown"]);
  assert.deepEqual(rows.map((row) => row.querySelector(".ops-summary p").textContent), [
    "Captured the screen", "Ran a command", "plugin.inspect",
  ]);
  assert.deepEqual(rows.map((row) => row.querySelector(".ops-time").textContent), [
    "10:00:03", "10:00:02", "10:00:01",
  ]);
  assert.equal(page.opsStatus.textContent, "3 operations in this view.");
  const text = page.opsList.textContent;
  for (const forbidden of ["https://", "url=", "command=", "panel-token", "denied by the gate"]) {
    assert.equal(text.includes(forbidden), false, `the Operations row must not render ${forbidden}`);
  }

  page.renderOps({ ...view, operations: [], machine_work: true, session: null });
  assert.equal(page.opsList.querySelectorAll(".ops-row").length, 0);
  assert.equal(page.opsStatus.textContent, "No operations recorded in Machine work.");

  page.renderOps({ ...view, operations: [], machine_work: false });
  assert.equal(page.opsStatus.textContent, "No operations recorded for this Session.");

  page.renderOps({ ...view, missing_session: true, operations: [] });
  assert.equal(page.opsStatus.textContent, "No matching work session. No other Session was used.");

  page.renderOps({ ...view, truncated: true });
  assert.equal(page.opsStatus.textContent, "Showing the newest 50 operations in this bounded view.");
});

test("polite live regions are rewritten only when their state actually changes", () => {
  const page = workspace();
  const status = new Element("span");
  page.context.workspaceStatus = status;

  page.context.setWorkspaceStatus("Live", false);
  assert.equal(status.textContent, "Live");
  assert.equal(status.className, "chip ok workspace-status-chip is-idle");
  const statusWrites = status.textWrites;
  page.context.setWorkspaceStatus("Live", false);
  assert.equal(status.textWrites, statusWrites, "an unchanged 1 s poll must not rewrite #workspace-status");

  page.context.setWorkspaceStatus("Live updates disconnected · retry 1/3", true);
  assert.equal(status.textWrites, statusWrites + 1, "a real state change is written");
  assert.equal(status.className, "chip warn workspace-status-chip is-alert");

  const view = {
    schema_version: 1,
    session: "session-a",
    machine_work: false,
    missing_session: false,
    truncated: false,
    operations: [
      { id: 1, at_ms: 1_700_000_001_000, time: "10:00:01", tool: "runs.exec", group: "runs", summary: "Ran a command", status: "running", session: "session-a", txn: null, outcome: "", key: "boot-a:1" },
    ],
  };
  page.renderOps(view);
  const opsWrites = page.opsStatus.textWrites;
  assert.equal(page.opsStatus.dataset.state, "success");
  page.renderOps(view);
  assert.equal(page.opsStatus.textWrites, opsWrites, "an unchanged Operations poll must not rewrite #ops-status");

  page.renderOps({ ...view, operations: [] });
  assert.equal(page.opsStatus.textWrites, opsWrites + 1, "a changed Operations state is written");
  assert.equal(page.opsStatus.dataset.state, "empty");
});

// Task 7 — Files preview UI. Every fetch below goes through the real call() boundary, so the token
// header, URL encoding, generation guards and focus rules are exercised as production code.
test("only file rows expose a Preview action, and preview fetch uses the token header and encoded path", async () => {
  const root = {
    root: "workspace", path: "", truncated: false,
    entries: [
      { name: "guide me.md", kind: "file", len: 12 },
      { name: "docs", kind: "directory", len: 0 },
      { name: "link", kind: "other", len: 0 },
    ],
  };
  const page = previewPage([root, {
    root: "workspace", path: "guide me.md", encoding: "utf8", bytes: 12, truncated: false, text: "hello preview",
  }]);
  await page.show();
  const actions = page.list.querySelectorAll("button").map((button) => ({
    id: button.id, path: button.dataset.path, name: button.getAttribute("aria-label"),
  }));
  assert.deepEqual(actions, [
    { id: "files-preview", path: "guide me.md", name: "Preview guide me.md" },
    { id: "", path: "docs", name: "Open directory docs" },
  ], "only a file row carries id=files-preview with its data-path; directories keep navigation");

  await page.clickPreview("guide me.md");
  assert.deepEqual(page.requests[1], {
    path: "/api/panel/files/preview?path=guide%20me.md",
    headers: { "x-summrise-panel": "fixture-panel-token" },
  });
  assert.equal(page.previewPane.hidden, false);
  assert.equal(page.previewText.textContent, "hello preview");
  assert.equal(page.previewStatus.dataset.state, "success");
  assert.equal(page.previewClose.hidden, false);
  assert.doesNotMatch(page.filesPane.textContent, /hostPath|\/tmp|private/);
});

test("the preview pane stays hidden until the first success and its first paint says Loading workspace preview…", async () => {
  const pending = deferred();
  const page = previewPage([FILES_ROOT, pending.promise]);
  await page.show();
  const button = page.previewButton("README.md");
  assert.equal(page.previewPane.hidden, true, "no successful answer means no visible pane");
  assert.equal(page.previewStatus.textContent, "Loading workspace preview…");
  const request = page.context.loadPreview("README.md", button);
  await page.settle();
  assert.equal(page.previewPane.hidden, true, "a pending answer must not reveal the pane");
  assert.equal(page.previewStatus.dataset.state, "loading");
  pending.resolve({ root: "workspace", path: "README.md", encoding: "utf8", bytes: 12, truncated: false, text: "ready" });
  await request;
  await page.settle();
  assert.equal(page.previewPane.hidden, false);
  assert.equal(page.previewText.textContent, "ready");
});

test("truncation is stated as first 64 KiB only and never presented as the whole file", async () => {
  const page = previewPage([FILES_ROOT, {
    root: "workspace", path: "README.md", encoding: "utf8", bytes: 65536, truncated: true, text: "x".repeat(64),
  }]);
  await page.show();
  await page.clickPreview("README.md");
  assert.equal(page.previewStatus.textContent.includes("first 64 KiB only"), true);
  assert.doesNotMatch(page.previewStatus.textContent, /whole|entire|complete file/i);
  assert.equal(page.previewPane.hidden, false);
});

test("not_text and too_large refusals keep the last good preview and show their own message", async () => {
  const page = previewPage([
    FILES_ROOT,
    { root: "workspace", path: "README.md", encoding: "utf8", bytes: 12, truncated: false, text: "the last good preview" },
    { status: 400, body: { error: "not_text", detail: "the file is not UTF-8 text" } },
    { status: 400, body: { error: "too_large", detail: "the file is too large to preview" } },
  ]);
  await page.show();
  await page.clickPreview("README.md");
  assert.equal(page.previewText.textContent, "the last good preview");

  await page.clickPreview("README.md");
  assert.equal(page.previewText.textContent, "the last good preview", "not_text must not erase a good preview");
  assert.match(page.previewStatus.textContent, /not UTF-8 text/);
  assert.equal(page.previewStatus.dataset.state, "refused");

  await page.clickPreview("README.md");
  assert.equal(page.previewText.textContent, "the last good preview", "too_large must not erase a good preview");
  assert.match(page.previewStatus.textContent, /too large to preview/);
  assert.equal(page.previewPane.hidden, false, "the last good preview stays visible");
  assert.doesNotMatch(page.previewStatus.textContent, /\/tmp|private|token/i);
});

test("a stale preview response is ignored after navigation, tab change and page invalidation", async () => {
  const pending = deferred();
  const page = previewPage([
    FILES_ROOT,
    pending.promise,
    { root: "workspace", path: "docs", entries: [{ name: "guide.md", kind: "file", len: 13 }], truncated: false },
  ]);
  await page.show();
  const button = page.previewButton("README.md");
  const request = page.context.loadPreview("README.md", button);
  await page.settle();
  await page.directory("docs");
  await page.settle();
  pending.resolve({ root: "workspace", path: "README.md", encoding: "utf8", bytes: 99, truncated: false, text: "stale content" });
  await request;
  await page.settle();
  assert.equal(page.previewPane.hidden, true, "a preview from a previous path must not reappear");
  assert.equal(page.previewText.textContent, "");

  page.context.showView("terminal");
  page.context.showView("files");
  await page.settle();
  assert.equal(page.previewPane.hidden, true, "a tab change must not resurrect a retired preview");
});

test("closing the preview returns focus to its button and clears the pane", async () => {
  const page = previewPage([FILES_ROOT, {
    root: "workspace", path: "README.md", encoding: "utf8", bytes: 12, truncated: false, text: "ready",
  }]);
  await page.show();
  await page.clickPreview("README.md");
  const button = page.previewButton("README.md");
  assert.equal(page.context.document.activeElement, button);
  await page.closePreview();
  assert.equal(page.context.document.activeElement, button, "Close must restore focus to the Preview button");
  assert.equal(page.previewPane.hidden, true);
  assert.equal(page.previewText.textContent, "");
  assert.equal(page.previewStatus.textContent, "Loading workspace preview…");
  assert.equal(page.previewClose.hidden, true);
});

test("a malformed preview answer is refused without exposing any content", async () => {
  const bad = [
    { root: "workspace", path: "docs", encoding: "utf8", bytes: 12, truncated: false, text: "wrong path" },
    { root: "shared", path: "README.md", encoding: "utf8", bytes: 12, truncated: false, text: "wrong root" },
    { root: "workspace", path: "README.md", encoding: "utf8", bytes: -1, truncated: false, text: "bad bytes" },
    { root: "workspace", path: "README.md", encoding: "utf8", bytes: 12, truncated: false, text: 42 },
  ];
  for (const body of bad) {
    const page = previewPage([FILES_ROOT, body]);
    await page.show();
    await page.clickPreview("README.md");
    assert.equal(page.previewPane.hidden, true, "an invalid answer must never reveal content");
    assert.equal(page.previewText.textContent, "");
    assert.equal(page.previewStatus.dataset.state, "failed");
    assert.doesNotMatch(page.filesPane.textContent, /wrong path|wrong root|bad bytes|42/);
  }
});

// Task 6 — bounded file diff fetch, stale-generation guard and focus. Every fetch goes through the
// real call() boundary, so the boot token, URL encoding, generation guards and focus rules are
// exercised as production code. The diff id is duplicated per row by design; JS selects by data-path.
const DIFF_GOOD = Object.freeze({
  schema_version: 1, path: "note.md", session: "work-a", baseline: "available",
  new_file: false, truncated: false,
  lines: [{ kind: "context", text: "kept line" }],
});

test("a diff button is selected by data-path and its fetch carries the boot token and encoded path and session", async () => {
  const page = filesPage([FILES_ROOT, {
    ...DIFF_GOOD, path: "guide me.md", lines: [{ kind: "added", text: "a change" }],
  }]);
  await page.show();
  const first = page.addDiffButton("guide me.md", "work-a");
  const second = page.addDiffButton("guide me.md", "work-b");
  assert.equal(first.id, "file-diff");
  assert.equal(second.id, "file-diff", "the id is duplicated per row by design");

  await page.clickDiff("guide me.md", "work-a");
  assert.deepEqual(page.requests[1], {
    path: "/api/panel/files/diff?path=guide%20me.md&session=work-a",
    headers: { "x-summrise-panel": "fixture-panel-token" },
  });
  assert.equal(page.diffPane.hidden, false, "a successful answer reveals the pane");
  assert.equal(page.diffText.textContent, "+ a change");
  assert.equal(page.diffStatus.dataset.state, "success");
  assert.equal(page.diffClose.hidden, false);
  assert.doesNotMatch(source, /getElementById\(["']file-diff["']\)/,
    "diff buttons must be selected by data-path, never the duplicated id");
});

test("a stale diff response is ignored after a session or tab change", async () => {
  const firstPending = deferred();
  const secondPending = deferred();
  const page = filesPage([FILES_ROOT, firstPending.promise, secondPending.promise]);
  await page.show();
  page.addDiffButton("note.md", "work-a");
  page.addDiffButton("note.md", "work-b");

  const first = page.context.fetchDiff("note.md", "work-a");
  await page.settle();
  // Session/tab change retires the in-flight answer before it lands.
  page.context.invalidateDiff();
  const second = page.context.fetchDiff("note.md", "work-b");
  await page.settle();

  secondPending.resolve({ ...DIFF_GOOD, session: "work-b", lines: [{ kind: "added", text: "second result" }] });
  await second;
  await page.settle();
  assert.equal(page.diffText.textContent, "+ second result");

  firstPending.resolve({ ...DIFF_GOOD, session: "work-a", lines: [{ kind: "added", text: "first stale result" }] });
  await first;
  await page.settle();
  assert.equal(page.diffText.textContent, "+ second result", "the stale first answer must never repaint the pane");
  assert.doesNotMatch(page.diffText.textContent, /stale/);
  assert.equal(page.diffStatus.dataset.state, "success");
});

test("diff honest states: truncation says first 200 diff lines only, no_baseline and not_text keep the last good diff", async () => {
  const truncated = { ...DIFF_GOOD, truncated: true, lines: [{ kind: "added", text: "cut line" }] };
  const page = filesPage([
    FILES_ROOT,
    DIFF_GOOD,
    truncated,
    { status: 404, body: { error: "no_baseline", detail: "/tmp/private host path" } },
    { status: 400, body: { error: "not_text", detail: "raw \u0000 bytes dump" } },
  ]);
  await page.show();
  page.addDiffButton("note.md", "work-a");

  await page.clickDiff("note.md", "work-a");
  assert.equal(page.diffStatus.textContent, "Workspace diff ready.");
  assert.equal(page.diffText.textContent, "  kept line");

  await page.clickDiff("note.md", "work-a");
  assert.match(page.diffStatus.textContent, /first 200 diff lines only/);
  assert.doesNotMatch(page.diffStatus.textContent, /whole|entire|complete/i);
  assert.equal(page.diffPane.hidden, false);

  await page.clickDiff("note.md", "work-a");
  assert.equal(page.diffStatus.dataset.state, "refused");
  assert.match(page.diffStatus.textContent, /no baseline/i);
  assert.equal(page.diffText.textContent, "+ cut line", "no_baseline keeps the last good diff");
  assert.doesNotMatch(page.diffStatus.textContent, /\/tmp|private|token|host path/i);

  await page.clickDiff("note.md", "work-a");
  assert.equal(page.diffStatus.dataset.state, "refused");
  assert.match(page.diffStatus.textContent, /not UTF-8 text/i);
  assert.equal(page.diffText.textContent, "+ cut line", "not_text keeps the last good diff");
  assert.doesNotMatch(page.diffStatus.textContent, /\/tmp|private|token/i);
});

test("closing the diff hides it and returns focus to the originating button", async () => {
  const page = filesPage([FILES_ROOT, DIFF_GOOD]);
  await page.show();
  const button = page.addDiffButton("note.md", "work-a");
  await page.clickDiff("note.md", "work-a");
  assert.equal(page.diffPane.hidden, false);
  assert.equal(page.context.document.activeElement, button, "the originating button owns focus after the click");
  await page.closeDiff();
  assert.equal(page.context.document.activeElement, button, "Close must restore focus to the originating button");
  assert.equal(page.diffPane.hidden, true);
  assert.equal(page.diffText.textContent, "");
  assert.equal(page.diffClose.hidden, true);
  assert.equal(page.diffStatus.textContent, "Loading workspace diff…");
});

test("diff line text is inserted as text never HTML and a failed fetch is never retried automatically", async () => {
  const payload = '<img src=x onerror="window.__xss=1">';
  const page = filesPage([FILES_ROOT, {
    ...DIFF_GOOD, lines: [{ kind: "added", text: payload }],
  }]);
  await page.show();
  page.addDiffButton("note.md", "work-a");
  await page.clickDiff("note.md", "work-a");
  assert.equal(page.diffText.textContent, `+ ${payload}`);
  assert.equal(page.diffText.children.length, 0, "no child element means no HTML parsing occurred");
  assert.doesNotMatch(source, /\.innerHTML\s*=/, "diff text is assigned with textContent only");
  assert.equal(page.requests.length, 2, "one listing + one diff fetch, no automatic retry");
});

test("a malformed diff answer is refused without exposing any line text", async () => {
  const bad = [
    { ...DIFF_GOOD, path: "other.md" },
    { ...DIFF_GOOD, session: "work-b" },
    { ...DIFF_GOOD, schema_version: 2 },
    { ...DIFF_GOOD, lines: [{ kind: "added", text: 42 }] },
  ];
  for (const body of bad) {
    const page = filesPage([FILES_ROOT, body]);
    await page.show();
    page.addDiffButton("note.md", "work-a");
    await page.clickDiff("note.md", "work-a");
    assert.equal(page.diffPane.hidden, true, "an invalid answer must never reveal content");
    assert.equal(page.diffText.textContent, "");
    assert.equal(page.diffStatus.dataset.state, "failed");
    assert.doesNotMatch(page.filesPane.textContent, /other\.md|42/);
  }
});
