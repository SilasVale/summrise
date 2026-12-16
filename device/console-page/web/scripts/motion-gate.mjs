// motion-gate measures genuine active built-Console views under context-level reduced motion.
// HTTP/MCP fixtures below are deterministic UI data: no real PTY, remote browser or native capture.
// Uses the existing manifest-installed Playwright; never installs dependencies or downloads Chromium.
import { chromium } from "playwright";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { mkdir, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";

const require = createRequire(import.meta.url);
const HTML_PATH = new URL("../dist/index.html", import.meta.url);
const HTML = readFileSync(HTML_PATH);
const FAVICON_PNG = readFileSync(new URL("../../assets/icon.png", import.meta.url));
// THE DESTINATION CONTRACT IS THE ONE INVENTORY. The rail labels, the page/tool headings and the
// surfaces the gate must reach are read from docs/superpowers/specs/layout-contract.json instead
// of a second hand-written map. The fifth destination is labelled by the contract (Device; the
// stage1 base still carries Machine until the rail-naming unification lands), while "Machine"
// stays the tab's own name either way. Read once at startup so drift fails before a browser starts.
const CONTRACT_PATH = new URL("../../../../docs/superpowers/specs/layout-contract.json", import.meta.url);
const LAYOUT_CONTRACT = JSON.parse(readFileSync(CONTRACT_PATH, "utf8"));
const CONTRACT_DESTINATIONS = LAYOUT_CONTRACT.navigation.destinations;
const DESTINATION_LABELS = Object.fromEntries(CONTRACT_DESTINATIONS.map((entry) => [entry.id, entry.label]));
const GLOBAL_DESTINATIONS = CONTRACT_DESTINATIONS.filter((entry) => entry.kind === "page");
const DEVICE_DESTINATIONS = CONTRACT_DESTINATIONS.filter((entry) => entry.nav.deviceTab);
const DEVICE_LABEL = DESTINATION_LABELS.device;
const contractSha256 = createHash("sha256").update(readFileSync(CONTRACT_PATH)).digest("hex");
// Sign-in has no destination and keeps its title; every other page h1 is its destination's label,
// and a Device tab's h1 is its parent destination's label. The Device tabs that draw a tool h2
// name it in the contract; Terminal's workspace draws no page-head h2, so it has no entry and its
// surface is asserted by data-ui-surface and the h1.
const PAGE_TITLES = { signin: "Sign in to the console", ...Object.fromEntries(GLOBAL_DESTINATIONS.map((entry) => [entry.surface, entry.label])) };
const TOOL_TITLES = Object.fromEntries(DEVICE_DESTINATIONS.filter((entry) => entry.heading?.h2).map((entry) => [entry.surface, entry.heading.h2]));
// Every contract destination must be reached by a measured scene: the four global pages and the
// six Device tabs, plus sign-in. Overview and Memory retired from the six-tab contract.
const EXPECTED_SURFACES = ["signin", ...GLOBAL_DESTINATIONS.map((entry) => entry.surface), ...DEVICE_DESTINATIONS.map((entry) => entry.surface)];
const EXECUTABLE = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || chromium.executablePath();
if (!existsSync(EXECUTABLE)) throw new Error("motion-gate: no installed Chromium; set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH to an existing owned browser");
const htmlSha256 = createHash("sha256").update(HTML).digest("hex");
if (process.env.CONSOLE_GATE_HTML_SHA256 && process.env.CONSOLE_GATE_HTML_SHA256 !== htmlSha256) throw new Error(`motion-gate: HTML changed before launch: ${htmlSha256}`);
const OUT = path.resolve(process.env.CONSOLE_GATE_ROOT || path.join(tmpdir(), `console-motion-gate-${process.pid}-${Date.now()}`));
await mkdir(OUT); // A supplied artifact directory must be fresh.
const inputs = { fixture: "HTTP/MCP UI fixture, no native execution", html: HTML_PATH.pathname, htmlSha256,
  gateSha256: createHash("sha256").update(readFileSync(new URL(import.meta.url))).digest("hex"),
  layoutContract: CONTRACT_PATH.pathname, layoutContractSha256: contractSha256,
  node: process.version, playwright: require.resolve("playwright"), playwrightVersion: require("playwright/package.json").version,
  executable: EXECUTABLE, pid: process.pid, reducedMotion: "reduce" };
await writeFile(path.join(OUT, "inputs.json"), JSON.stringify(inputs, null, 2) + "\n");
const NOW = Date.now();
const LONG = "Fixture record — complete readable evidence / 夹具记录：完整可读的设备事实与操作结果。".repeat(3);
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
const DEVICE = { id: "motion-device", name: "DESKTOP-MOTION", online: true, version: "0.3.42", last_seen_ms: NOW,
  host: { os: { name: "Linux", release: "Linux", version: "fixture", arch: "x86_64" }, cpu: { cores: 4 },
    sessions: [{ id: 2, state: "active" }], helper: { registered: true, pid: 42, session: 2 } } };
const AUDIT = { ts_ms: NOW - 1000, kind: "mcp", device_id: DEVICE.id, tool: "runs.exec", caller: "client", status: 200, detail: "run motion-run exited 0" };
const RUN = { id: "motion-run", command: "echo", args: [LONG], cwd: ".", exit_code: 0, timed_out: false,
  duration_ms: 1, started_at_ms: NOW - 1000, stdout_bytes: 0, stderr_bytes: 0 };
const PLUGIN = { id: "motion-plugin", namespace: "motion", name: "Motion fixture", version: "1", state: "running", tools: 1, path: "/fixture/plugin", last_error: null };
const TOOLS = ["terminal.create", "terminal.list", "terminal.read", "terminal.screen", "plugins.list", "forward.list", "monitor.list", "memory.list"];
const TOKEN = { id: "motion-token", name: "Motion token", kind: "device", device_id: DEVICE.id, tools: ["terminal.read"], allow_destructive: false, created_at_ms: NOW - 1000 };
const streams = new Set();
const errors = [];
let opened = false;
let signedIn = false;
// The page's hidden work session and transaction (B2b): the umbrella's `terminal.create {goal}`
// never flips `opened` and never takes the operator's `motion-session` id.
const work = { seq: 0, sessions: new Map(), txns: new Map() };
const REQUIRED_NO_SESSION = new Set([
  "browser.close", "browser.eval", "browser.navigate", "browser.open", "browser.screenshot",
  "browser.shutdown", "files.list", "files.mkdir", "files.read", "files.write", "host.restart",
  "memory.list", "memory.search", "monitor.add", "monitor.probe", "monitor.remove", "plugins.add",
  "plugins.logs", "plugins.remove", "plugins.restart", "runs.exec", "screen.capture",
  "system.net_test", "system.process_kill"
]);
const SESSION_REQUIRED = (name) =>
  `${name}: session_required: this call must ride a session: create one with \`terminal.create\`, then \`txn.begin {session, purpose}\` and pass \`txn\` on calls that name no session`;
const answer = (body) => ({ result: { content: [{ type: "text", text: typeof body === "string" ? body : JSON.stringify(body) }] } });
function toolReply(name, args) {
  if (REQUIRED_NO_SESSION.has(name) && !work.txns.has(String(args?.txn ?? ""))) {
    return { result: { isError: true, content: [{ type: "text", text: SESSION_REQUIRED(name) }] } };
  }
  switch (name) {
    case "terminal.list": {
      const sessions = [...work.sessions].map(([id, entry]) => ({ id, kind: "pty", started_at_ms: NOW,
        holder: { kind: "mesh", token_id: null }, goal: { text: entry.goal, by: { kind: "mesh", token_id: null }, at_ms: NOW } }));
      if (opened) sessions.push({ id: "motion-session", kind: "pty", started_at_ms: NOW,
        holder: { kind: "console", token_id: null }, goal: { text: LONG, by: { kind: "console", token_id: null }, at_ms: NOW } });
      return answer(sessions);
    }
    case "terminal.create": {
      if (typeof args?.goal === "string" && args.goal.length > 0) {
        work.seq += 1;
        const id = `motion-work-${work.seq}`;
        work.sessions.set(id, { txn: null, goal: args.goal });
        return answer({ id });
      }
      opened = true;
      return answer({ id: "motion-session" });
    }
    case "txn.begin": {
      const session = String(args?.session ?? "");
      const hidden = work.sessions.get(session);
      if (hidden) {
        if (hidden.txn) {
          return { result: { isError: true, content: [{ type: "text", text: "txn.begin: txn_already_open: a transaction is already open for that scope; commit or abort it first" }], structuredContent: { txn: hidden.txn, purpose: args.purpose } } };
        }
        const txn = `motion-work-txn-${session.slice("motion-work-".length)}`;
        hidden.txn = txn;
        work.txns.set(txn, session);
        return answer({ txn, started_at_ms: NOW, goal_at_start: null });
      }
      return answer({ txn: "motion-txn-1", started_at_ms: NOW, goal_at_start: null });
    }
    case "txn.commit":
    case "txn.abort": {
      const txn = String(args?.txn ?? "");
      work.txns.delete(txn);
      for (const entry of work.sessions.values()) if (entry.txn === txn) entry.txn = null;
      return answer({ txn, state: name === "txn.commit" ? "committed" : "aborted" });
    }
    case "terminal.close": {
      const id = String(args?.id ?? "");
      const hidden = work.sessions.get(id);
      if (hidden) {
        work.sessions.delete(id);
        if (hidden.txn) work.txns.delete(hidden.txn);
        return answer({ closed: true, txn_aborted: hidden.txn });
      }
      return answer({ closed: true });
    }
    case "terminal.resize": return answer({ cols: 80, rows: 24 });
    case "terminal.read": return answer({ data: "", cursor: args.cursor ?? 0 });
    case "terminal.screen": return answer({ lines: ["Motion fixture / 动态效果夹具"] });
    case "browser.list": return answer([{ id: "motion-page", title: "Fixture page", url: "https://example.test", type: "page" }]);
    case "browser.screenshot": return answer({ data: PNG, bytes: Buffer.from(PNG, "base64").length });
    case "screen.capture": return answer({ data: PNG, width: 1, height: 1 });
    case "files.list": return answer([{ name: "notes.txt", kind: "file", len: Buffer.byteLength(LONG + "\n") }]);
    case "files.read": return answer(LONG + "\n");
    case "runs.list": return answer([RUN]);
    case "runs.get": return answer(RUN);
    case "plugins.list": return answer([PLUGIN]);
    case "plugins.logs": return answer({ lines: [LONG] });
    case "memory.list": return answer({ ok: true, results: [{ id: "motion-memory", title: LONG, content: LONG, tags: ["fixture"] }] });
    case "monitor.list": return answer({ ok: true, interval_secs: 15, targets: [{ id: "motion-watch", host: "service.example.test", port: 19000, path: "/health",
      summary: { probes: 1, up: 1, down: 0, up_pct: 100, up_now: true, since_ms: NOW, drops: 0, last_status: 200 } }] });
    // B0 canonical wire: forward.list answers a FLAT array of flat rows.
    case "forward.list": return answer([{ name: LONG, listen: "127.0.0.1:19001", target: "service.example.test:19000", via: "operator@gateway.example.test:22",
      listening: true, since_ms: NOW, attempts: 1, connections: 0, last_error: null }]);
    case "system.process_list": return answer([{ pid: 4242, name: "fixture-process", memory_kb: 1024 }]);
    case "state.get": return answer({ health: { status: "ok", version: DEVICE.version, pid: 42421, poisoned: false }, state: {},
      events: [{ id: 1, event: "fixture.state.read", tool: "state.get", decision: "allow", ok: true, transport: "console", ts_ms: NOW }] });
    default: throw new Error(`Unimplemented motion fixture tool: ${name}`);
  }
}
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, "http://127.0.0.1");
    const route = url.pathname;
    if (route === "/" || route === "/index.html") { res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" }); return res.end(HTML); }
    if (["/assets/icon.png", "/assets/icon-16.png", "/assets/icon-32.png", "/favicon.ico"].includes(route)) { res.writeHead(200, { "content-type": "image/png", "cache-control": "no-store" }); return res.end(FAVICON_PNG); }
    // The page asks the entry and panel doors who it is at boot. They belong to the device, not
    // to this fixture, and the browser gate answers 404 for both too: the page reads that as "no
    // identity to check", while a 500 puts it on "This door's identity did not check out".
    if (route === "/entry/identity" || route === "/api/panel/bootstrap") { res.writeHead(404, { "content-type": "application/json" }); return res.end("{}"); }
    if (route === "/events" || /^\/terminal\/[^/]+\/[^/]+\/stream$/.test(route)) {
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
      res.write(route === "/events" ? `event: snapshot\ndata: ${JSON.stringify({ lines: [AUDIT], running: [] })}\n\n`
        : `event: output\ndata: ${JSON.stringify({ data: "Motion fixture / 动态效果夹具\r\n", cursor: Buffer.byteLength("Motion fixture / 动态效果夹具\r\n") })}\n\n`);
      streams.add(res);
      const timer = setInterval(() => res.write(": ping\n\n"), 25000);
      req.on("close", () => { streams.delete(res); clearInterval(timer); });
      return;
    }
    let payload;
    if (route === "/auth" && req.method === "POST") { signedIn = true; payload = { token: "motion-fixture-token", expires_at_ms: NOW + 3600000 }; }
    else if (route === "/session") payload = signedIn ? { authenticated: true, email: "motion@gate.test", via: "token" } : { authenticated: false, access: { configured: false } };
    else if (route === "/health") payload = { status: "ok", devices: 1, online: 1, uptime_s: 60, version: "motion-fixture" };
    else if (route === "/fleet") payload = [DEVICE];
    else if (route === "/workspace") payload = { id: "motion-workspace", name: "Motion workspace", policy: "open", principals: 1, granted: [DEVICE.id] };
    else if (route === "/installer") payload = { available: false };
    else if (route === "/tokens") payload = [TOKEN];
    else if (route === "/denials" || /^\/fleet\/[^/]+\/connections$/.test(route)) payload = [];
    // The console's static registry: the page's one catalogue (D1/O21). `/fleet/:id/tools` is
    // retired, so an unexpected call falls through to the unimplemented-request error below.
    else if (route === "/tools") payload = TOOLS.map((name) => ({ name, description: `${name} on the motion fixture`, destructive: name === "terminal.create" }));
    else if (route === "/audit") payload = [AUDIT];
    else if (route === "/audit/day") payload = { client_calls: 1, failed: 0, console: 0, console_failed: 0, poll: 0, poll_failed: 0, unattributed: 0, day_start_ms: new Date(NOW).setHours(0, 0, 0, 0) };
    else if (route === "/audit/source") payload = { file: "audit.jsonl", bytes: 128, oldest_ts_ms: AUDIT.ts_ms, newest_ts_ms: AUDIT.ts_ms, max_bytes: 8388608, rotations: 0 };
    else if (route === "/journal/read") payload = { device: DEVICE.id, journal: false, oldest_seq: 0, last_seq: 0, rows: [], more: false, read_at_ms: NOW, unknown: false };
    else if (route === "/journal/day") payload = { device: DEVICE.id, journal: false, day_start_ms: Number(url.searchParams.get("from")), day_end_ms: Number(url.searchParams.get("to")), oldest_seq: 0, last_seq: 0, scanned: 0, more: false,
      calls: Object.fromEntries(["console", "panel", "mesh", "loopback", "unknown"].map((key) => [key, { calls: 0, failed: 0 }])), read_at_ms: NOW, unknown: false };
    else if (route === "/mcp" && req.method === "POST") {
      let body = "";
      for await (const chunk of req) body += chunk;
      const call = JSON.parse(body).request.params;
      payload = toolReply(call.name, call.arguments ?? {});
    } else throw new Error(`Unimplemented motion fixture request: ${req.method} ${route}`);
    res.writeHead(200, { "content-type": "application/json", "cache-control": "no-store" });
    res.end(JSON.stringify(payload));
  } catch (error) {
    errors.push(error.message);
    res.writeHead(500, { "content-type": "application/json" });
    res.end(JSON.stringify({ error: error.message }));
  }
});

/** Every element still MOVING for a readable length of time. 0.01ms is not motion. */
const moving = () => {
  const out = [];
  for (const el of document.querySelectorAll("body *")) {
    if (!el.getClientRects().length || !el.checkVisibility({ checkVisibilityCSS: true, checkOpacity: true })) continue;
    const s = getComputedStyle(el);
    for (const d of s.transitionDuration.split(",")) {
      const ms = parseFloat(d) * (d.includes("ms") ? 1 : 1000);
      if (ms > 1) { out.push(`${(el.className || el.tagName).toString().slice(0, 30)}:${d}`); break; }
    }
    // Keep the actual moving-duration predicate, including each duration in animation lists.
    const durations = s.animationDuration.split(",");
    if (s.animationName.split(",").some((name, i) => {
      const d = durations[i % durations.length];
      return name.trim() !== "none" && parseFloat(d) * (d.includes("ms") ? 1 : 1000) > 1;
    })) {
      out.push(`animation:${s.animationName} on ${(el.className || el.tagName).toString().slice(0, 26)}`);
    }
  }
  return out;
};

let context;
const measured = [];
try {
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const base = `http://127.0.0.1:${server.address().port}`;
  // Context option precedes page creation, navigation, and every measured UI state.
  context = await chromium.launchPersistentContext(path.join(OUT, "profile"), { executablePath: EXECUTABLE, headless: true, colorScheme: "light", forcedColors: "none", viewport: { width: 1440, height: 960 }, reducedMotion: "reduce" });
  const page = context.pages()[0];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() !== "error") return;
    // The entry and panel doors belong to the device, not to this fixture: both are answered 404
    // (the browser gate excuses the same two by URL) and the browser logs each as a resource
    // error on every load. Excused by URL so no other 404 is let through.
    if (message.text().includes("404") &&
      ["/entry/identity", "/api/panel/bootstrap"].some((route) => (message.location()?.url ?? "").includes(route))) return;
    errors.push(message.text());
  });
  const measure = async (name, ready, surface, overlay = false) => {
    await page.locator(ready).first().waitFor({ state: "visible", timeout: 10000 });
    if (name === "screen" || name === "browser") {
      await page.waitForFunction((selector) => { const img = document.querySelector(selector); return img instanceof HTMLImageElement && img.complete && img.naturalWidth === 1; }, ready, { timeout: 10000 });
    }
    if (surface === "machine") await page.waitForFunction(() => {
      const health = document.querySelector('.self-view .self-health');
      return health?.textContent.includes('pid 42421') && health.querySelector('.chip')?.textContent.trim() === 'ok' && [...document.querySelectorAll('.self-view .self-event .self-what')].some((node) => node.textContent.includes('fixture.state.read state.get'));
    }, null, { timeout: 10000 });
    if (name === "terminal") await page.waitForFunction(() => document.querySelector('.term-host:not([hidden]) .xterm-rows')?.textContent.includes('Motion fixture / 动态效果夹具'), null, { timeout: 10000 });
    const facts = await page.evaluate(({ surface, overlay }) => {
      const main = document.querySelector("main#main, .login-wrap");
      const dialog = [...document.querySelectorAll('[role="dialog"]')].filter((el) => el.getClientRects().length).at(-1);
      if (!main || main.dataset.uiSurface !== surface || (overlay && !dialog)) throw new Error(`Wrong active motion surface: ${main?.dataset.uiSurface}, wanted ${surface}`);
      const visible = (node) => node.getClientRects().length > 0 && node.checkVisibility({ checkVisibilityCSS: true });
      const headings = [...main.querySelectorAll('h1')].filter(visible).map((node) => node.textContent.trim());
      const tools = [...main.querySelectorAll('.device-content .page-head[data-heading-level="2"] h2')].filter(visible).map((node) => node.textContent.trim());
      return { surface: main.dataset.uiSurface, density: main.dataset.uiDensity, reducedMotion: matchMedia("(prefers-reduced-motion: reduce)").matches, headings, tools, browserMode: !!main.querySelector('.browser-pane')?.checkVisibility({ checkVisibilityCSS: true }),
        dialog: dialog?.getAttribute("aria-label") || dialog?.querySelector("h2")?.textContent || null, hash: location.hash };
    }, { surface, overlay });
    if (!facts.reducedMotion) throw new Error(`${name}: context is not reduced motion`);
    // The contract's destination label is the page h1; Device's h1 is its destination's label
    // (Machine on the stage1 base, Device once the rail-naming unification lands), not the
    // machine's name. The picker is the one Device state that names its own choice.
    const expectedHeading = name === 'picker' ? 'Choose a machine' : PAGE_TITLES[surface] ?? DEVICE_LABEL;
    if (facts.headings.length !== 1 || facts.headings[0] !== expectedHeading) throw new Error(`${name}: wrong A3 page/machine heading ${JSON.stringify(facts.headings)}`);
    // Screen's Browser view is the one second view with its own tool heading; the contract names
    // the desktop view (`Screen`) and BrowserPane draws `Browser` in its place.
    const expectedTool = surface === 'screen' && facts.browserMode ? 'Browser' : TOOL_TITLES[surface];
    if (name !== 'picker' && expectedTool && (facts.tools.length !== 1 || facts.tools[0] !== expectedTool)) throw new Error(`${name}: wrong A3 active tool h2 ${JSON.stringify(facts.tools)}`);
    const slow = await page.evaluate(moving);
    if (slow.length) throw new Error(`${name}: ${slow.length} element(s) still move under prefers-reduced-motion — ${slow.slice(0, 4).join(", ")}`);
    measured.push({ name, ...facts, moving: slow });
    await page.screenshot({ path: path.join(OUT, `${name}.png`) });
    console.log(`motion-gate: ${name}: active ${surface}, 0 elements moving under reduce`);
  };
  await page.goto(base, { waitUntil: "domcontentloaded" });
  await measure("signin", ".login input", "signin");
  await page.getByLabel("Operator token").fill("motion-fixture-token");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await measure("home", ".machine-work-card", "home");
  // Home's first screen states the fleet facts in one verdict line, not the four retired
  // `.metric-value` cards: wait for all four spans to carry numbers before leaving Home.
  await page.waitForFunction(() => {
    const line = document.querySelector(".home-verdict-line");
    return [".home-verdict-online", ".home-verdict-offline", ".home-verdict-attention", ".home-verdict-total"]
      .every((selector) => /^\d+/.test(line?.querySelector(selector)?.textContent.trim() ?? ""));
  }, null, { timeout: 10000 });
  // The rail names the fifth destination with the contract's label; its title also carries the
  // selected machine's name once one is chosen, so the role name - the visible label - is the
  // stable handle, not the title.
  await page.locator('nav.rail').getByRole('button', { name: DEVICE_LABEL, exact: true }).click();
  await measure("picker", ".picker li", "terminal");
  await page.getByRole("button", { name: "Open DESKTOP-MOTION", exact: true }).click();
  const go = async (hash) => page.evaluate((value) => { location.hash = value; }, hash);
  const selectSection = async (scope, label) => {
    const tab = scope.getByRole("tablist", { name: "Connect sections", exact: true }).getByRole("tab", { name: label, exact: true });
    await tab.click();
    const id = await tab.getAttribute("aria-controls");
    if (!id || await tab.getAttribute("aria-selected") !== "true") throw new Error(`${label}: no selected owned connection panel`);
    const selector = `[role="tabpanel"][id=${JSON.stringify(id)}]`;
    await scope.locator(selector).waitFor({ state: "visible", timeout: 10000 });
    if (label === "Clients and tokens") {
      const client = scope.locator(selector).getByRole("tablist", { name: "Client", exact: true }).getByRole("tab", { selected: true });
      const clientId = await client.getAttribute("aria-controls");
      if (!clientId) throw new Error("Selected client has no owned panel");
      await scope.locator(`[role="tabpanel"][id=${JSON.stringify(clientId)}] pre.code`).waitFor({ state: "visible", timeout: 10000 });
    }
    return selector;
  };
  await go("#device/terminal");
  // The connect form is the dialog's entry now; New session opens the default shell without one.
  await page.getByRole("button", { name: "Connect…", exact: true }).click();
  await measure("terminal-new", '[role="dialog"] #connect-kind', "terminal", true);
  for (const kind of ["ssh", "serial", "pty"]) {
    await page.getByLabel("Kind", { exact: true }).selectOption(kind);
    await measure(`terminal-new-${kind}`, '[role="dialog"] #connect-kind', "terminal", true);
  }
  await page.getByRole("dialog", { name: "New terminal session" }).getByRole("button", { name: "Open", exact: true }).click();
  await measure("terminal", ".term-host:not([hidden]) .xterm", "terminal");
  // Access is one page of sections now, not endpoint/credential tabs: its scene waits for both
  // the Workspace access facts and the Clients and tokens registry row to be drawn.
  for (const [name, hash, ready, surface] of [
    ["machines", "#machines", ".fleet-inventory .fleet-row", "machines"],
    ["access", "#access", ".access-page:has(.workspace-facts):has(.token-row)", "access"],
    ["activity", "#activity", ".timeline-row", "activity"],
    ["files", "#device/files", ".files-list", "files"],
    ["runs", "#device/runs", ".runs-row", "runs"],
    ["tools", "#device/tools", ".plugin-row", "tools"],
    ["machine", "#device/machine", ".forward-row", "machine"]
  ]) {
    await go(hash);
    await measure(name, ready, surface);
  }
  await page.locator('.account > summary').focus();
  await page.keyboard.press("Enter");
  await measure("account", ".account[open] .account-pop", "machine");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Connect a client", exact: true }).click();
  const connect = page.getByRole("dialog", { name: "Connect a client" });
  // The sheet has two sections now: the endpoint and the one credentials section that holds the
  // client configuration and the mint form (ConnectSheet TAB_LABEL); the token registry is
  // Access's, so the revoke overlay is measured there.
  for (const tab of ["Endpoint", "Clients and tokens"]) {
    const selectedPanel = await selectSection(connect, tab);
    await measure(`connect-${tab.toLowerCase()}`, `[role="dialog"] ${selectedPanel}`, "machine", true);
  }
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await go("#device/files");
  await page.getByRole("button", { name: "notes.txt", exact: true }).click();
  await measure("files-editor", "#files-editor", "files");
  await page.locator("#files-editor").fill(LONG + " changed");
  await page.locator(".files-viewer").getByRole("button", { name: "Close", exact: true }).click();
  await measure("files-discard", '[role="dialog"] .modal-actions', "files", true);
  await page.getByRole("dialog", { name: "Discard unsaved changes?" }).getByRole("button", { name: "Cancel", exact: true }).click();
  await go("#device/tools");
  await page.locator(".plugin-row").waitFor({ state: "visible" });
  await page.getByRole("button", { name: "Add plugin", exact: true }).first().click();
  await measure("plugin-add", '[role="dialog"] .add-plugin', "tools", true);
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await page.locator(".plugin-actions summary").click();
  await page.locator(".plugin-actions").getByRole("button", { name: "Logs", exact: true }).click();
  await page.locator(".plugin-logs pre").getByText(LONG, { exact: true }).waitFor({ state: "visible" });
  await measure("plugin-logs", ".plugin-logs pre", "tools", true);
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await page.locator(".plugin-actions").getByRole("button", { name: "Remove", exact: true }).click();
  await measure("plugin-remove", '[role="dialog"] .remove-plugin', "tools", true);
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await page.locator(".tool-row").first().click();
  await measure("tool-schema", '[aria-label="Input schema"]', "tools", true);
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await go("#device/screen");
  await page.getByRole("button", { name: "Capture screen", exact: true }).click();
  await measure("screen", ".screen-shot", "screen");
  await page.getByRole("button", { name: "Browser", exact: true }).click();
  await page.getByLabel("Page", { exact: true }).selectOption("motion-page");
  await page.getByRole("button", { name: "Refresh view", exact: true }).click();
  await measure("browser", ".browser-shot", "screen");
  // A3's separate evidence inspector is populated from a real selected record.
  await go("#activity");
  const record = page.locator(".timeline-row button.timeline-line").first();
  await record.click();
  const evidence = page.locator(".activity-inspector:not(.is-empty)");
  await evidence.locator('[aria-label="Selected evidence details"]').waitFor({ state: "visible", timeout: 10000 });
  if (await record.getAttribute("aria-expanded") !== "true" || !(await evidence.textContent()).includes("runs.exec")) throw new Error("Selected Activity record has no populated owned evidence");
  await measure("activity-evidence", ".activity-inspector:not(.is-empty)", "activity");
  await evidence.getByRole("button", { name: "Close evidence", exact: true }).click();
  if (!await record.evaluate((node) => node === document.activeElement)) throw new Error("Closing evidence lost its record trigger");
  await go("#access");
  const access = page.locator(".access-page");
  // Access's sections are one page now. Its credentials half is the registry row itself: open the
  // row's record for the endpoint/tools/id facts (the old Endpoint tab) before measuring the
  // revoke overlay that the destination owns.
  const tokenRow = access.locator(".token-row").first();
  await tokenRow.waitFor({ state: "visible", timeout: 10000 });
  await tokenRow.locator(".token-disclosure").click();
  const tokenRecord = access.locator(".token-record").first();
  await tokenRecord.waitFor({ state: "visible", timeout: 10000 });
  if (!(await tokenRecord.textContent()).includes("Endpoint")) throw new Error("Selected Access token record has no endpoint facts");
  await measure("access-token-record", ".access-page .token-record", "access");
  await tokenRow.getByRole("button", { name: "Revoke", exact: true }).click();
  await measure("token-revoke", '[role="dialog"] .modal-actions', "access", true);
  await page.getByRole("dialog", { name: 'Revoke "Motion token"?' }).getByRole("button", { name: "Cancel", exact: true }).click();
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await page.setViewportSize({ width: 390, height: 844 });
  await go("#home");
  await measure("home-phone", ".machine-work-card", "home");
  const navigation = page.getByRole("button", { name: "Navigation", exact: true });
  for (const close of ["button", "escape", "backdrop", "current-route"]) {
    await navigation.click();
    await page.waitForFunction(() => {
      const nav = document.querySelector('.workspace-sidebar'), trigger = document.querySelector('.workspace-nav-toggle');
      return trigger?.getAttribute('aria-expanded') === 'true' && document.querySelector('.topbar')?.inert === true && nav?.contains(document.activeElement);
    }, null, { timeout: 10000 });
    await measure(`navigation-${close}`, ".workspace-sidebar:not([hidden]) nav.rail", "home", true);
    if (close === "button") await page.locator(".workspace-nav-close").click();
    else if (close === "escape") await page.keyboard.press("Escape");
    else if (close === "backdrop") await page.locator(".workspace-nav-backdrop").click({ position: { x: 380, y: 300 } });
    else await page.getByRole("navigation", { name: "Destinations", exact: true }).getByRole("button", { name: PAGE_TITLES.home, exact: true }).click();
    await page.waitForFunction(() => document.querySelector(".workspace-nav-toggle") === document.activeElement && document.querySelector(".workspace-nav-toggle").getAttribute("aria-expanded") === "false", null, { timeout: 10000 });
  }
  await go("#activity");
  await page.locator(".timeline-row button.timeline-line").first().click();
  await measure("activity-evidence-phone", '.activity-inspector.is-sheet [aria-label="Selected evidence details"]', "activity", true);
  await page.keyboard.press("Escape");
  const expected = EXPECTED_SURFACES;
  const covered = new Set(measured.map((scene) => scene.surface));
  if (expected.some((surface) => !covered.has(surface))) throw new Error(`Missing A3 reduced-motion surfaces: ${expected.filter((surface) => !covered.has(surface)).join(", ")}`);
  if (errors.length) throw new Error(`Fixture/page errors: ${errors.join(" ;; ")}`);
  console.log(`motion-gate: PASS — ${measured.length} genuine active views/overlays, 0 elements moving under context reduce`);
  process.exitCode = 0;
} catch (error) {
  console.error(`motion-gate: FAIL — ${error.message}`);
  process.exitCode = 1;
} finally {
  try {
    await writeFile(path.join(OUT, "motion.json"), JSON.stringify({ inputs, passed: process.exitCode === 0, measured, errors }, null, 2) + "\n");
  } finally {
    try { if (context) await context.close(); } finally {
      for (const stream of streams) stream.end();
      server.closeAllConnections();
      if (server.listening) await new Promise((resolve) => server.close(resolve));
    }
  }
}
