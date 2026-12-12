// CDP connection and page control: the bounded Cdp transport, owned-Chrome
// launch/shutdown, navigation, viewport/zoom, keyboard/mouse primitives and
// the same-origin Fetch network boundary.
// Split from scripts/device-ui-browser.mjs (architecture refactor R5); the entry
// module re-exports the public names so existing import paths are unchanged.
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { MissingBrowser, browserProfileRoot, browserSharedMemoryArgs, findChrome } from './chrome.mjs';

export const delay = ms => new Promise(r => setTimeout(r, ms));
export const requireThat = (value, detail) => { if (!value) throw new Error(detail); };
// Chromium's own targets are not pages the panel can drive. Newer builds add auxiliary kinds
// (`service_worker`, `browser_ui`, ...); a browser-control page is only useful when it has a page
// socket and is not one of Chrome's internal UI schemes. Keep about: acceptable: a fresh browser
// often exposes only about:blank, and older Chromium did too.
const INTERNAL_PAGE_SCHEMES = ['devtools://', 'chrome://', 'chrome-untrusted://', 'edge://'];
export const isRealPageTarget = target => !!target && target.type === 'page' && target.type !== 'browser_ui' && target.type !== 'service_worker'
  && typeof target.webSocketDebuggerUrl === 'string' && target.webSocketDebuggerUrl.startsWith('ws')
  && !INTERNAL_PAGE_SCHEMES.some(scheme => String(target.url || '').toLowerCase().startsWith(scheme));

// Bounded CDP commands reject on protocol errors, socket loss, and timeout. No error object from
// Chrome is printed: those objects can contain expression source, URLs, or private page values.
export function commandDiagnostic(error) {
  // A NODE FS ERROR IS ITSELF THE ANSWER. The errno says whether the profile was busy
  // (ENOTEMPTY/EBUSY), unreadable (EACCES) or already gone (ENOENT); dropping it left the
  // CI failure unreadable ("kind":"command" and nothing else).
  const errno = typeof error.code === 'string' && error.code ? error.code : null;
  return { kind: error.kind || (errno ? 'cleanup' : 'command'), ...(error.method ? { method: error.method } : {}),
    ...(Number.isInteger(error.protocolCode) ? { code: error.protocolCode } : {}),
    ...(error.protocolClass ? { classification: error.protocolClass } : {}), ...(error.protocolReason ? { reason: error.protocolReason } : {}),
    ...(errno && !error.protocolReason ? { reason: errno + (error.syscall ? ' during ' + error.syscall : '') } : {}),
    ...(error.fetch ? { fetch: error.fetch } : {}) };
}
function protocolClass(message) {
  if (/interception|request.*id|invalid.*state|already|not.*paused/i.test(message)) return 'interception-state';
  if (/method/i.test(message)) return 'method';
  return 'protocol';
}

function protocolReason(message) {
  if (/invalid interception.?id|invalid.*request.*id/i.test(message)) return 'invalid-interception-id';
  if (/only.*response.*stage|not.*response.*stage|headers.*received/i.test(message)) return 'wrong-response-stage';
  if (/already|handled/i.test(message)) return 'already-handled';
  if (/body.*taken|body.*stream/i.test(message)) return 'body-taken';
  return 'other';
}
function fetchErrorReason(reason) {
  return ['Failed','Aborted','TimedOut','AccessDenied','ConnectionClosed','ConnectionReset','ConnectionRefused','ConnectionAborted','ConnectionFailed','NameNotResolved','InternetDisconnected','AddressUnreachable','BlockedByClient','BlockedByResponse'].includes(reason) ? reason : reason === undefined ? 'absent' : 'other';
}

// A CDP exception object can carry source, URLs and private page values. Keep only a bounded class
// signature: whether the page's own script failed, or an in-flight request was aborted by the
// navigation boundary this gate imposes. Nothing from the exception text enters the report.
export function exceptionSignature(event) {
  const details = event?.exceptionDetails;
  const firstLine = typeof details?.exception?.description === 'string' ? details.exception.description.split('\n')[0]
    : typeof details?.text === 'string' ? details.text : '';
  if (/failed to fetch|networkerror|load failed|abort(?:ed|error)?|err_aborted|blocked by client|net::/i.test(firstLine)) return 'network-abort';
  return 'other';
}

export class Cdp {
  constructor(socket) {
    this.socket = socket; this.next = 0; this.pending = new Map(); this.listeners = new Map(); this.paused = new Map();
    this.fetchTasks = new Set(); this.releaseTasks = new Set(); this.commandFailures = []; this.eventErrors = []; this.pauseMetadata = new Map(); this.pageEpoch = 0; this.interaction = 'startup'; this.sequence = 0;
    socket.addEventListener('message', event => {
      this.sequence += 1;
      let message;
      try { message = JSON.parse(String(event.data)); } catch { return; }
      if (message.id) {
        const entry = this.pending.get(message.id);
        if (!entry) return;
        this.pending.delete(message.id); clearTimeout(entry.timer);
        if (message.error) entry.reject(Object.assign(new Error('CDP protocol error: ' + entry.method),
          { kind: 'protocol', method: entry.method, protocolCode: message.error.code, protocolClass: protocolClass(message.error.message || ''), protocolReason: protocolReason(message.error.message || ''), ...(entry.fetch ? { fetch: { ...entry.fetch, cancellation: entry.lease?.cancelSequence ? entry.lease.cancelSequence < entry.releaseSequence ? 'before-release' : 'during-release' : 'not-observed' } } : {}) }));
        else entry.resolve(message.result || {});
      } else {
        for (const listener of this.listeners.get(message.method) || []) {
          const task = Promise.resolve().then(() => listener(message.params || {})).catch(error => {
            this.eventFailure = true;
            if (this.eventErrors.length < 32) this.eventErrors.push({ event: message.method, ...commandDiagnostic(error) });
          });
          if (message.method === 'Fetch.requestPaused') {
            this.fetchTasks.add(task); task.then(() => this.fetchTasks.delete(task));
          }
        }
      }
    });
    socket.addEventListener('close', () => this.rejectPending());
    socket.addEventListener('error', () => this.rejectPending('transport'));
  }
  rejectPending(kind = 'closed') {
    for (const p of this.pending.values()) { clearTimeout(p.timer); p.reject(Object.assign(new Error('CDP connection closed'), { kind, method: p.method })); }
    this.pending.clear();
  }
  on(name, listener) {
    const list = this.listeners.get(name) || new Set(); list.add(listener); this.listeners.set(name, list);
    return () => list.delete(listener);
  }
  send(method, params = {}, origin = 'direct') {
    if (method === 'Browser.close' && this.browserControl) return this.browserControl.send(method, params);
    const release = /^Fetch\.(?:continueRequest|continueResponse|failRequest|fulfillRequest)$/.test(method);
    // Claim this pause synchronously. Waiting for Chrome's ACK leaves it visible to cleanup, and
    // that ACK can also arrive after the SAME request's response-stage pause has been recorded.
    const lease = this.fetchLeases?.get(params.requestId);
    const releaseSequence = release ? ++this.sequence : 0;
    const firstClaim = !!lease && !lease.claimed;
    const metadata = this.pauseMetadata.get(params.requestId);
    const fetch = metadata ? { ...metadata, origin, ownership: this.paused.has(params.requestId) ? 'paused' : 'absent', firstClaim } : undefined;
    if (release && lease && firstClaim) { lease.claimed = true; lease.releaseSequence = releaseSequence; }
    if (release) { this.paused.delete(params.requestId); this.pauseMetadata.delete(params.requestId); }
    const command = new Promise((resolveCommand, reject) => {
      const id = ++this.next;
      // A loaded runner can hold a renderer command (notably Emulation.setDeviceMetricsOverride)
      // longer than 15 s; one premature timeout leaves Fetch in a broken state and every later
      // interaction then reports "Fetch navigation boundary is not active". A 45 s bound covers the
      // observed stall while still failing a genuinely hung command.
      const timer = setTimeout(() => { this.pending.delete(id); reject(Object.assign(new Error('CDP command timeout: ' + method), { kind: 'timeout', method })); }, Number(process.env.PANEL_FIX_CDP_TIMEOUT_MS || 45000));
      this.pending.set(id, { resolve: resolveCommand, reject, timer, method, fetch, lease, releaseSequence, firstClaim });
      try { this.socket.send(JSON.stringify({ id, method, params })); }
      catch { clearTimeout(timer); this.pending.delete(id); reject(Object.assign(new Error('CDP send failed'), { kind: 'transport', method })); }
    });
    if (release) {
      this.releaseTasks.add(command);
      command.then(() => this.releaseTasks.delete(command), error => {
        this.releaseTasks.delete(command);
        if (this.commandFailures.length < 32) this.commandFailures.push(commandDiagnostic(error));
      });
    }
    return command;
  }
  async drainFetch() {
    const end = Date.now() + 15000;
    while (this.fetchTasks.size || this.releaseTasks.size) {
      if (Date.now() >= end) throw Object.assign(new Error('Fetch handlers did not drain'), { kind: 'timeout', method: 'Fetch.drain' });
      const work = [...this.fetchTasks, ...this.releaseTasks];
      let timer;
      let answers;
      try {
        answers = await Promise.race([Promise.allSettled(work), new Promise((_, reject) => {
          timer = setTimeout(() => reject(Object.assign(new Error('Fetch handlers did not drain'), { kind: 'timeout', method: 'Fetch.drain' })), Math.max(1, end - Date.now()));
        })]);
      } finally { clearTimeout(timer); }
      const failed = answers.find(answer => answer.status === 'rejected');
      if (failed) throw failed.reason;
    }
  }
  async evaluate(expression) {
    const answer = await this.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true, userGesture: true });
    requireThat(!answer.exceptionDetails && answer.result?.type !== 'error', 'browser evaluation failed');
    return answer.result?.value;
  }
  async until(expression, detail, timeout = 10000) {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      if (await this.evaluate(expression)) return;
      await delay(60);
    }
    throw new Error(detail);
  }
  close() { this.socket.close(); this.rejectPending(); }
}

export async function openBrowser(chrome = findChrome()) {
  const profileRoot = browserProfileRoot();
  const profile = mkdtempSync(join(profileRoot, 'device-ui-browser-'));
  // THE OWNED CHROME GETS ITS OWN PROCESS GROUP. Chrome's helpers - the zygote, the
  // renderers, the GPU process - outlive the launcher when the launcher is signalled, and an
  // orphan that still holds the profile keeps that directory busy, so the removal below fails
  // with a real ENOTEMPTY/EBUSY and the evidence says the cleanup failed for a reason nobody
  // can act on. A group of its own is what makes "end this invocation's Chrome" mean the whole
  // tree, and only this invocation's tree: the group is created by this spawn.
  const browser = spawn(chrome, ['--headless=new', '--disable-gpu', '--no-sandbox', ...browserSharedMemoryArgs(profileRoot),
    '--disable-background-networking', '--disable-component-update', '--no-first-run', '--no-default-browser-check',
    '--no-proxy-server', '--remote-debugging-address=127.0.0.1', '--remote-debugging-port=0',
    `--user-data-dir=${profile}`, 'about:blank'], { stdio: 'ignore', detached: true });
  // End every process of this invocation's group, and the launcher itself. The group id is the
  // launcher's pid because the detached spawn made it a group leader; a group that is already
  // gone answers ESRCH, which is the ordinary "nothing left to end" case.
  const signalOwnedTree = signal => {
    let signalled = false;
    if (typeof browser.pid === 'number') {
      try { process.kill(-browser.pid, signal); signalled = true; } catch { signalled = false; }
    }
    try { browser.kill(signal); signalled = true; } catch { /* the launcher is already gone */ }
    return signalled;
  };
  // A node that dies must not leave its owned Chrome running: the group is ended here as well.
  const endOwnedTreeOnExit = () => signalOwnedTree('SIGKILL');
  // Whether any process of this invocation's group is still alive. A group that is gone answers
  // ESRCH, which is the ordinary "nothing left" case.
  const ownedTreeAlive = () => {
    if (typeof browser.pid !== 'number') return false;
    try { process.kill(-browser.pid, 0); return true; } catch { return false; }
  };
  process.once('exit', endOwnedTreeOnExit);
  let spawnFailed = false;
  browser.on('error', () => { spawnFailed = true; });
  let cdp;
  let browserControl;
  const stop = async () => {
    let politeError;
    let closeAcknowledged = false;
    const alive = () => browser.exitCode === null && browser.signalCode === null && !spawnFailed;
    if (alive()) {
      const exited = new Promise(r => browser.once('exit', r));
      // Let Chrome stop its profile-writing children before removing the owned directory. Closing
      // the page socket and immediately SIGTERM-ing the launcher can race those final writes.
      try {
        if (cdp && cdp.socket.readyState === WebSocket.OPEN) { await cdp.send('Browser.close'); closeAcknowledged = true; }
        else if (cdp) throw Object.assign(new Error('CDP connection closed before shutdown'), { kind: 'closed', method: 'Browser.close' });
        else signalOwnedTree('SIGTERM');
      } catch (error) { politeError = error; }
      await Promise.race([exited, delay(3000)]);
      if (alive()) { politeError ||= Object.assign(new Error('owned Chromium required signal fallback'), { kind: 'owned-exit', method: 'Browser.close' }); signalOwnedTree('SIGTERM'); await Promise.race([exited, delay(2000)]); }
      if (alive()) { signalOwnedTree('SIGKILL'); await Promise.race([exited, delay(2000)]); }
      if (alive()) {
        const failure = new Error('owned Chromium did not exit before cleanup');
        if (politeError) { politeError.cleanupFailures = [{ step: 'owned-exit', error: commandDiagnostic(failure) }]; throw politeError; }
        throw failure;
      }
    }
    if (cdp && !politeError && !closeAcknowledged) politeError = Object.assign(new Error('owned Chromium close acknowledgement missing'), { kind: 'owned-exit', method: 'Browser.close' });
    if (cdp && !politeError && (browser.exitCode !== 0 || browser.signalCode !== null)) {
      politeError = Object.assign(new Error('owned Chromium did not exit normally'), { kind: 'owned-exit', method: 'Browser.close' });
    }
    try {
      cdp?.close(); browserControl?.close();
      // THE LAUNCHER IS GONE, BUT ITS HELPERS MAY NOT BE. An orphan that survived the launcher
      // (the launcher was killed, or it exited before its children did) still writes into the
      // profile, and a file that appears between the directory read and the removal leaves the
      // directory not empty. End the whole owned group and wait for it to be gone, so the removal
      // is not racing a writer that is still writing.
      signalOwnedTree('SIGKILL');
      for (let attempt = 0; attempt < 40 && ownedTreeAlive(); attempt += 1) await delay(50);
      // Delete only the unique profile created by THIS invocation, after verifying its absolute path.
      const actual = realpathSync(profile);
      requireThat(dirname(actual) === realpathSync(profileRoot) && basename(actual).startsWith('device-ui-browser-')
        && actual === profile, 'refusing unexpected browser profile cleanup');
      // The removal retries for a bounded time: the kernel closes a dying process's handles a
      // moment after the signal, and a file written in that moment would otherwise be read as a
      // directory that is not empty.
      rmSync(actual, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    } catch (error) {
      if (!politeError) throw error;
      politeError.cleanupFailures = [{ step: 'owned-profile', error: commandDiagnostic(error) }];
    }
    process.removeListener('exit', endOwnedTreeOnExit);
    if (politeError) throw politeError;
  };
  try {
    let port;
    let browserPath;
    // CHROME'S FIRST LAUNCH ON A LOADED RUNNER CAN TAKE MINUTES, NOT SECONDS. The measured
    // launch on this host publishes the port after ~21 s with a tmpfs profile; the old
    // thirty-second budget ended the wait while the browser was still building its caches,
    // and the browser was then reported as one that had never started. The wait is three
    // minutes now, and it still ends at once when the browser is gone.
    for (let i = 0; i < 1800; i += 1) {
      if (spawnFailed || browser.exitCode !== null) throw new MissingBrowser('Chromium did not start');
      try { const lines = readFileSync(join(profile, 'DevToolsActivePort'), 'utf8').split('\n'); port = Number(lines[0]); browserPath = lines[1]; } catch {}
      if (port) break;
      await delay(100);
    }
    if (!port) throw new MissingBrowser('Chromium did not open its debugging port');
    requireThat(/^\/devtools\/browser\/[a-z0-9-]+$/i.test(browserPath || ''), 'invalid owned browser control endpoint');
    // THE PORT FILE IS WRITTEN BEFORE THE HTTP ENDPOINT ACCEPTS, AND THE FIRST LIST CAN COME
    // BACK WITHOUT A PAGE TARGET. Both are the browser still coming up rather than a broken
    // browser, so the list is asked for again for a while before it is treated as a failure.
    let pages = [];
    for (let i = 0; i < 20; i += 1) {
      try {
        const response = await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(5000) });
        const listed = await response.json();
        pages = Array.isArray(listed) ? listed : [];
        if (pages.some(isRealPageTarget)) break;
      } catch (error) {
        if (i === 19) throw error;
      }
      await delay(250);
    }
    const page = pages.find(isRealPageTarget) || pages.find(item => item.type === 'page');
    requireThat(page?.webSocketDebuggerUrl, 'Chromium has no page target');
    const socket = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((r, reject) => {
      const timer = setTimeout(() => reject(new Error('CDP open timeout')), 5000);
      socket.addEventListener('open', () => { clearTimeout(timer); r(); }, { once: true });
      socket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('CDP open failed')); }, { once: true });
    });
    cdp = new Cdp(socket);
    // Browser.close belongs to the browser connection: closing its page target can destroy the
    // page's transport before that transport delivers the close acknowledgement.
    const controlSocket = new WebSocket(`ws://127.0.0.1:${port}${browserPath}`);
    await new Promise((resolveControl, reject) => {
      const timer = setTimeout(() => { controlSocket.close(); reject(new Error('owned browser control open timeout')); }, 5000);
      controlSocket.addEventListener('open', () => { clearTimeout(timer); resolveControl(); }, { once: true });
      controlSocket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('owned browser control open failed')); }, { once: true });
    });
    browserControl = new Cdp(controlSocket); cdp.browserControl = browserControl;
    await cdp.send('Page.enable'); await cdp.send('Page.setLifecycleEventsEnabled', { enabled: true });
    await cdp.send('Runtime.enable'); await cdp.send('Network.enable');
    return { cdp, stop };
  } catch (error) { await stop(); throw error; }
}

export async function navigate(cdp, url) {
  if (cdp.prepareNavigation) await cdp.prepareNavigation();
  await navigateDocument(cdp, url);
}

async function navigateDocument(cdp, url) {
  const loaded = new Set();
  const remove = cdp.on('Page.lifecycleEvent', event => { if (event.name === 'load') loaded.add(event.loaderId); });
  try {
    const result = await cdp.send('Page.navigate', { url });
    requireThat(!result.errorText, 'browser navigation refused');
    if (result.loaderId) {
      const end = Date.now() + 10000;
      while (!loaded.has(result.loaderId) && Date.now() < end) await delay(50);
      requireThat(loaded.has(result.loaderId), 'new document did not finish loading');
    }
    await cdp.until(`location.href === ${JSON.stringify(url)} && document.readyState === 'complete'`, 'page did not finish loading');
    await cdp.evaluate('document.fonts.ready.then(() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))))');
  } finally { remove(); }
}
// THE VIEWPORT CHANGE AND THE PAGE'S RESIZE EVENT ARE TWO STEPS. Emulation.setDeviceMetricsOverride
// updates layout and media queries synchronously, but the page sees the change as an async
// `resize` event; panel-workspace.js moves the single aria-current="page" token in that handler
// (syncCurrentPage). A capture taken in between measures the old nav ownership: CI artifacts
// 47539232482 (200% zoom), 47560980526 and 47562364357 (Files) each failed ops-current-route /
// ops-app-bar-current / navigation that way. Arm a page-side witness BEFORE the override and wait
// for the actual event, so every capture site is synchronized without assuming a marker shape
// (the Activity page legitimately renders more than one marker at phone widths).
async function setViewportMetrics(cdp, params) {
  let current = null;
  try { current = await cdp.evaluate('innerWidth'); } catch { /* document mid-navigation: no capture follows */ }
  await cdp.evaluate(`(() => {
    window.__viewportResizeSeen = false;
    if (!window.__viewportResizeWitness) {
      window.__viewportResizeWitness = true;
      addEventListener('resize', () => { window.__viewportResizeSeen = true; });
    }
  })()`);
  await cdp.send('Emulation.setDeviceMetricsOverride', params);
  // Chrome dispatches no resize when the width is unchanged; waiting would invent a timeout.
  if (current !== null && current !== params.width) {
    await cdp.until('window.__viewportResizeSeen === true',
      `the ${params.width}px viewport resize did not dispatch`, 5000);
  }
}

export async function viewport(cdp, width) {
  await setViewportMetrics(cdp, { width, height: 900, deviceScaleFactor: 1, mobile: false });
}
// A device-metrics change reaches the page as an async `resize` event. panel-workspace.js moves
// the single aria-current="page" token in its resize handler (syncCurrentPage), so a layout
// snapshot taken between the override and that event sees the token still owned by the nav that
// is now hidden — CI artifact 47560980526 attempt-1: panel-files-failed at 390px, one page token
// on the hidden rail, zero on the phone app bar, gate check `ops-app-bar-current`. Poll the
// rendered ownership facts before capturing; never relax the "exactly one visible marker" check.
const CURRENT_PAGE_MARKER_EXPRESSION = `(() => {
  const tokens = selector => [...document.querySelectorAll(selector)]
    .filter(link => link.getAttribute('aria-current') === 'page').length;
  return {
    narrow: matchMedia('(max-width: 700px)').matches,
    appBar: tokens('nav.local-tabbar a'),
    rail: tokens('aside.local-sidebar > nav.local-nav a'),
    menu: tokens('details.local-mobile-menu > nav.local-nav a'),
    pageTokens: tokens('[aria-current="page"]'),
  };
})()`;

/** Fail-closed decision for one current-page marker sample after a viewport change. */
export function currentPageMarkerFailure(facts, width) {
  if (!facts || typeof facts !== 'object' || !Number.isFinite(facts.pageTokens)) {
    return 'current-page marker facts were not captured';
  }
  const narrow = width <= 700;
  if (facts.narrow !== narrow) return `media query reports ${facts.narrow ? 'phone' : 'wide'} for ${width}px`;
  if (facts.pageTokens !== 1) return `document has ${facts.pageTokens} current-page tokens; expected exactly one`;
  const owner = narrow ? facts.appBar : facts.rail;
  const other = narrow ? facts.rail + facts.menu : facts.appBar + facts.menu;
  if (owner !== 1 || other !== 0) {
    return `current-page marker not owned by the rendered ${narrow ? 'phone app bar' : 'desktop rail'} (appBar=${facts.appBar}, rail=${facts.rail}, menu=${facts.menu})`;
  }
  return null;
}

/** Bound the wait for the shell's resize-driven current-page sync; surface last facts on timeout. */
export async function waitForCurrentPageMarker(cdp, width, { timeout = 5000, interval = 60 } = {}) {
  const end = Date.now() + timeout;
  let facts;
  let failure;
  let attempts = 0;
  do {
    facts = await cdp.evaluate(CURRENT_PAGE_MARKER_EXPRESSION);
    failure = currentPageMarkerFailure(facts, width);
    attempts += 1;
    if (!failure) return { facts, failure: null, attempts };
    if (Date.now() + interval > end) break;
    await delay(interval);
  } while (Date.now() < end);
  throw Object.assign(new Error(`current-page marker did not settle at ${width}px: ${failure}; last facts ${JSON.stringify(facts)}`),
    { audit: { check: 'ops-app-bar-current-settle', detail: failure, facts, attempts } });
}

// Page scale is reset by EVERY device-metrics override, so the override must come first.
// mobile:true makes the page zoomable even when its document has no viewport meta (the Rust
// panel has none); without it some Chrome builds silently keep visualViewport.scale at 1.
// The resulting facts are read back so a runner that ignores emulation cannot pass as a product.
const ZOOM_FACTS_EXPRESSION = `(() => ({
  scale: visualViewport?.scale || 1, visualWidth: visualViewport?.width || innerWidth,
  layoutWidth: innerWidth, documentWidth: document.documentElement.scrollWidth,
  clientWidth: document.documentElement.clientWidth,
}))()`;

/** Fail-closed decision for one 200% visual-zoom sample: scale AND a layout consequence. */
export function visualZoomFailure(facts, { zoom = 2, cssWidth = 1280 } = {}) {
  const scale = facts?.scale, visualWidth = facts?.visualWidth, layoutWidth = facts?.layoutWidth;
  if (!Number.isFinite(scale) || Math.abs(scale - zoom) > 0.01) return `visual viewport scale ${scale} is not ${zoom} (page scale was not applied)`;
  const expectedVisualWidth = cssWidth / zoom;
  if (!Number.isFinite(visualWidth) || Math.abs(visualWidth - expectedVisualWidth) > 2) return `visual viewport width ${visualWidth} is not ${expectedVisualWidth} at ${zoom * 100}-percent zoom`;
  if (!Number.isFinite(layoutWidth) || Math.abs(layoutWidth - cssWidth) > 1) return `layout viewport width ${layoutWidth} is not ${cssWidth}`;
  if (facts.documentWidth > facts.clientWidth + 1) return `horizontal overflow ${facts.documentWidth}px exceeds ${facts.clientWidth}px at ${zoom * 100}-percent zoom`;
  return null;
}

/** Establish 200% zoom deterministically, then measure it; never report an unapplied scale as pass. */
export async function applyVisualZoom(cdp, { zoom = 2, cssWidth = 1280, height = 900 } = {}) {
  await setViewportMetrics(cdp, { width: cssWidth, height, deviceScaleFactor: 1, mobile: true });
  let facts;
  for (let attempt = 0; attempt < 2; attempt += 1) {
    await cdp.send('Emulation.setPageScaleFactor', { pageScaleFactor: zoom });
    facts = await cdp.evaluate(ZOOM_FACTS_EXPRESSION);
    if (!visualZoomFailure(facts, { zoom, cssWidth })) return { facts, failure: null };
  }
  return { facts, failure: visualZoomFailure(facts, { zoom, cssWidth }) };
}

export async function key(cdp, keyName, code = keyName, virtualKey = 0) {
  const text = keyName === 'Enter' ? { text: '\r', unmodifiedText: '\r' } : {};
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: keyName, code, windowsVirtualKeyCode: virtualKey, nativeVirtualKeyCode: virtualKey, ...text });
  await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: keyName, code, windowsVirtualKeyCode: virtualKey, nativeVirtualKeyCode: virtualKey });
}
export async function tabTo(cdp, selector) {
  for (let i = 0; i < 120; i += 1) {
    await key(cdp, 'Tab', 'Tab', 9);
    if (await cdp.evaluate(`document.activeElement?.matches(${JSON.stringify(selector)})`)) return;
  }
  throw new Error('required control unreachable in keyboard order');
}
export async function shiftTabTo(cdp, selector) {
  for (let i = 0; i < 120; i += 1) {
    for (const type of ['keyDown', 'keyUp']) await cdp.send('Input.dispatchKeyEvent', {
      type, key: 'Tab', code: 'Tab', windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9, modifiers: 8 });
    if (await cdp.evaluate(`document.activeElement?.matches(${JSON.stringify(selector)})`)) return;
  }
  throw new Error('required control unreachable in reverse keyboard order');
}

export async function keyboardStart(cdp) {
  await cdp.evaluate(`(() => {document.body.setAttribute('tabindex','-1'); document.body.focus(); document.body.removeAttribute('tabindex');window.scrollTo(0,0)})()`);
}
export async function click(cdp, selector) {
  if (selector === '#browser-close' || selector === '#browser-stop' || selector === '#session-end') {
    await cdp.evaluate('window.confirm = () => true');
  }
  const point = await cdp.evaluate(`(() => {
    const e = document.querySelector(${JSON.stringify(selector)}); if (!e) return null;
    const ownDisclosure = e.tagName === 'SUMMARY' ? e.parentElement : null;
    for (let p=e.parentElement;p;p=p.parentElement) if(p.tagName==='DETAILS' && p!==ownDisclosure) p.open=true;
    e.scrollIntoView({block:'center'}); const r=e.getBoundingClientRect();
    return r.width && r.height ? {x:r.x+r.width/2,y:r.y+r.height/2}:null;
  })()`);
  requireThat(point, 'required interactive control missing or hidden');
  await cdp.send('Input.dispatchMouseEvent', { type: 'mousePressed', ...point, button: 'left', clickCount: 1 });
  await cdp.send('Input.dispatchMouseEvent', { type: 'mouseReleased', ...point, button: 'left', clickCount: 1 });
}
export async function screenshot(cdp, file) {
  const layout = await cdp.send('Page.getLayoutMetrics');
  const size = layout.cssContentSize || layout.contentSize;
  requireThat(size?.width > 0 && size?.height > 0 && size.height < 100000, 'invalid full-page screenshot bounds');
  const image = await cdp.send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: true,
    clip: { x: 0, y: 0, width: size.width, height: size.height, scale: 1 } });
  writeFileSync(file, Buffer.from(image.data, 'base64'));
}

// Visual fixtures carry a fixed SSR clock and synthetic token. Freeze their live projection at the
// facts already in the document instead of replacing them with the acceptance server's real audit.
export function workspaceFixtureView() {
  const select = document.querySelector('#session-select');
  const selected = select?.value || 'machine';
  const rows = [...document.querySelectorAll('#workspace-events [data-event-id]')].map(row => {
    const evidence = {};
    for (const term of row.querySelectorAll('.workspace-event-evidence dt')) {
      evidence[term.textContent.trim()] = term.nextElementSibling?.textContent.trim() || '';
    }
    const instant = row.querySelector('time')?.getAttribute('datetime');
    const key = row.dataset.eventKey;
    if (!key) throw new Error('SSR workspace row is missing data-event-key');
    const separator = key.lastIndexOf(':');
    if (separator <= 0) throw new Error('SSR workspace row has an invalid data-event-key');
    return {
      id: Number(row.dataset.eventId), source_boot: key.slice(0, separator), key,
      at_ms: instant ? Date.parse(instant) : 0,
      time: row.querySelector('.workspace-event-time')?.textContent.trim() || '',
      tool: evidence.Tool || '', group: row.dataset.group || '',
      summary: row.querySelector('.workspace-event-summary p')?.textContent.trim() || '',
      status: row.dataset.status || '', session: row.dataset.session || null, txn: row.dataset.txn || null,
      args: evidence.Arguments === '(none recorded)' ? '' : evidence.Arguments || '',
      outcome: evidence.Outcome === 'not recorded' ? '' : evidence.Outcome || '',
    };
  });
  const counts = [...document.querySelectorAll('.workspace-counts span')].map(node => node.textContent.trim());
  return {
    schema_version: 1,
    selected_session: selected === 'machine' ? null : selected,
    machine_work: selected === 'machine',
    missing_session: [...(select?.options || [])].some(option => option.selected && option.textContent.startsWith('Missing session')),
    audit_unreadable: !!document.querySelector('#workspace-unreadable'),
    sessions: [...(select?.options || [])].filter(option => option.value !== 'machine' && !option.textContent.startsWith('Missing session')).map(option => ({
      id: option.value, kind: '', shell: '', holder: '', goal: null, goal_by: null, state: 'closed',
      open_txn: null, open_purpose: null, last_call: null, last_call_at_ms: null, alive: false, started_at_ms: 0,
    })),
    events: rows,
    counts: { calls: Number(counts[0]?.match(/\d+/)?.[0] || 0), failures: Number(counts[1]?.match(/\d+/)?.[0] || 0), refusals: Number(counts[2]?.match(/\d+/)?.[0] || 0) },
    truncated: !!document.querySelector('#workspace-bounded'),
  };
}

export async function installNetworkBoundary(cdp, baseUrl) {
  const state = { blocked: 0, errors: 0, errorSignatures: [], handler: null, responseHandler: null, responseObservers: new Set(), leases: new Map(), births: new Map(), cancelled: new Set(), retiredCount: 0, visualFixture: true, phase: 'active', generation: 0, boundaries: 0 };
  const patterns = [
    { urlPattern: '*', requestStage: 'Request' },
    { urlPattern: baseUrl + '/api/terminal/*/read*', requestStage: 'Response' },
    { urlPattern: baseUrl + '/api/terminal/create', requestStage: 'Response' }
  ];
  const requireOwnedPauses = () => {
    for (const requestId of cdp.paused.keys()) requireThat(state.leases.get(requestId)?.generation === state.generation, 'unowned Fetch pause at navigation boundary');
  };
  const retireDisabledLeases = () => {
    requireOwnedPauses();
    for (const [requestId, lease] of state.leases) {
      requireThat(lease.generation === state.generation, 'unexpected Fetch lease generation');
      lease.retired = true;
      cdp.paused.delete(requestId); cdp.pauseMetadata.delete(requestId); state.leases.delete(requestId);
    }
  };
  cdp.fetchLeases = state.leases;
  cdp.on('Network.requestWillBeSent', event => {
    state.births.set(event.requestId, { epoch: cdp.pageEpoch, interaction: cdp.interaction });
    if (state.births.size > 512) state.births.delete(state.births.keys().next().value);
  });
  cdp.on('Runtime.exceptionThrown', event => {
    state.errors += 1;
    if (state.errorSignatures.length < 8) state.errorSignatures.push(exceptionSignature(event));
  });
  cdp.on('Page.frameNavigated', event => { if (!event.frame.parentId) cdp.pageEpoch += 1; });
  cdp.on('Network.loadingFailed', event => {
    if (!event.canceled) return;
    state.cancelled.add(event.requestId);
    if (state.cancelled.size > 256) state.cancelled.delete(state.cancelled.values().next().value);
    for (const [requestId, lease] of state.leases) {
      if (lease.networkId !== event.requestId) continue;
      lease.retired = true; lease.cancelSequence = ++cdp.sequence; state.retiredCount += 1;
      if (state.leases.get(requestId) === lease) { cdp.paused.delete(requestId); cdp.pauseMetadata.delete(requestId); state.leases.delete(requestId); }
    }
  });
  cdp.on('Fetch.requestPaused', async event => {
    const responseStage = event.responseStatusCode !== undefined || event.responseErrorReason !== undefined;
    const lease = { networkId: event.networkId, responseStage, retired: false, claimed: false, generation: state.generation };
    if (event.networkId && state.cancelled.has(event.networkId)) { state.retiredCount += 1; return; }
    state.leases.set(event.requestId, lease);
    const current = () => !lease.retired && state.leases.get(event.requestId) === lease && cdp.paused.has(event.requestId);
    cdp.paused.set(event.requestId, event.responseStatusCode !== undefined || event.responseErrorReason !== undefined);
    const url = new URL(event.request.url);
    cdp.pauseMetadata.set(event.requestId, { stage: responseStage ? 'response' : 'request', kind: /\/api\/terminal\/[^/]+\/read$/.test(url.pathname) ? 'terminal-read' : url.pathname === '/api/terminal/create' ? 'terminal-create' : url.pathname === '/api/activity' ? 'activity' : url.pathname.startsWith('/api/runs/') ? 'run-detail' : 'other', epoch: cdp.pageEpoch, interaction: cdp.interaction, birth: state.births.get(event.networkId) || { epoch: 'unknown', interaction: 'unknown' }, statusPresent: event.responseStatusCode !== undefined, statusClass: event.responseStatusCode ? Math.trunc(event.responseStatusCode / 100) + 'xx' : 'none', errorReason: fetchErrorReason(event.responseErrorReason), networkIdPresent: !!event.networkId });
    // Enforce the original request-origin policy even while ordinary pauses are queued.
    if (!responseStage && !['data:', 'blob:', 'about:'].includes(url.protocol) && url.origin !== baseUrl) {
      state.blocked += 1;
      await cdp.send('Fetch.failRequest', { requestId: event.requestId, errorReason: 'BlockedByClient' }); return;
    }
    // During quiescence new pauses belong to the retiring domain and remain held until
    // Fetch.disable acknowledges their release. No command races that domain shutdown.
    if (state.phase !== 'active') {
      if (state.phase === 'disabled') retireDisabledLeases();
      return;
    }
    try {
    if (event.responseErrorReason !== undefined) {
      await cdp.send('Fetch.failRequest', { requestId: event.requestId, errorReason: 'Aborted' }); return;
    }
    if (event.responseStatusCode !== undefined) {
      for (const observer of state.responseObservers) { await observer(event); if (!current()) return; }
      if (state.responseHandler && await state.responseHandler(event)) return;
      if (!current()) return;
      await cdp.send('Fetch.continueResponse', { requestId: event.requestId }, 'auto-response'); return;
    }
    if (state.visualFixture && url.pathname === '/api/activity') {
      // SSR visual fixtures have a deliberately fixed boot/cursor; polling the live registry would
      // overwrite the fixture's state. Keep this transport fixture explicit in every matrix record.
      const next = await cdp.evaluate(`Number(document.querySelector('#feed')?.dataset.next?.split('.').at(-1)) || 0`);
      if (!current()) return;
      await fulfill(cdp, event, { rows: [], next, more: false, counts: null }); return;
    }
    if (state.visualFixture && url.pathname === '/api/terminal') {
      await fulfill(cdp, event, { sessions: [] }); return;
    }
    if (state.visualFixture && url.pathname === '/api/panel/workspace') {
      const view = await cdp.evaluate(`(${workspaceFixtureView.toString()})()`);
      if (!current()) return;
      await fulfill(cdp, event, view); return;
    }
    if (state.visualFixture && url.pathname === '/api/panel/browser') {
      await fulfill(cdp, event, { targets: [] }); return;
    }
    if (state.handler && await state.handler(event)) return;
    if (!current()) return;
    await cdp.send('Fetch.continueRequest', { requestId: event.requestId });
    } finally { if (!cdp.paused.has(event.requestId) && state.leases.get(event.requestId) === lease) state.leases.delete(event.requestId); }
  });
  await cdp.send('Fetch.enable', { patterns });
  cdp.prepareNavigation = async () => {
    requireThat(state.phase === 'active', 'Fetch navigation boundary is not active');
    state.phase = 'quiescing';
    await cdp.drainFetch();
    requireOwnedPauses();
    // Fetch is temporarily off only behind an acknowledged network-level guard. Drain
    // policy refusals again before disabling so they cannot race that domain transition.
    await cdp.send('Network.setBlockedURLs', { urls: ['http://*', 'https://*', 'ws://*', 'wss://*'] });
    // Chrome's URL block list does not cover new WebSocket handshakes. Offline
    // is scoped to this owned page and remains acknowledged until Fetch is active again.
    await cdp.send('Network.emulateNetworkConditions', { offline: true, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
    await cdp.drainFetch();
    requireOwnedPauses();
    await cdp.send('Fetch.disable');
    state.phase = 'disabled';
    retireDisabledLeases();
    // The old document exits only after its Fetch domain relinquishes ownership. Keep
    // interception off on this owned blank document, then restore the SAME patterns before
    // any target HTML or boot script can issue requests.
    await navigateDocument(cdp, 'about:blank');
    state.phase = 'arming';
    await cdp.send('Fetch.enable', { patterns });
    requireThat(!state.leases.size && !cdp.paused.size, 'unexpected Fetch pause before target document');
    await cdp.send('Network.setBlockedURLs', { urls: [] });
    await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: 0, downloadThroughput: -1, uploadThroughput: -1 });
    state.generation += 1; state.boundaries += 1; state.phase = 'active';
  };
  return state;
}
export async function fulfill(cdp, event, body, status = 200, headers = []) {
  const url = new URL(event.request.url);
  if (url.pathname.startsWith('/api/panel/browser')) {
    const payload = event.request.postData ? JSON.parse(event.request.postData) : {};
    const session = url.searchParams.get('session') || payload.session;
    requireThat(session === 'machine' || /^session-[A-Za-z0-9_-]+$/.test(session || ''),
      `Browser request omitted its selected Session: ${url.pathname}`);
  }
  await cdp.send('Fetch.fulfillRequest', { requestId: event.requestId, responseCode: status,
    responseHeaders: [{ name: 'content-type', value: 'application/json' }, ...headers],
    body: Buffer.from(typeof body === 'string' ? body : JSON.stringify(body)).toString('base64') });
}

