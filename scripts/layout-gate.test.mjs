// Self-tests for the layout gate itself. Each fixture is a real document measured by a real
// headless Chromium through the same gate CI runs: a compliant page must be green, and a page that
// violates exactly one new invariant must be red on that invariant's code. No product file is read.
import test from "node:test";
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const GATE = join(dirname(fileURLToPath(import.meta.url)), "layout-gate.mjs");

// A working binary, not merely an executable one: on shared runners `google-chrome` can answer
// --version yet never publish DevToolsActivePort. The Playwright cache the responsive sweep used is
// preferred when present; CHROME always wins.
function chromeCandidates() {
  const candidates = [process.env.CHROME].filter(Boolean);
  const cache = process.env.PLAYWRIGHT_BROWSERS_PATH || join(homedir(), ".cache", "ms-playwright");
  if (existsSync(cache)) {
    for (const dir of readdirSync(cache)
      .filter((name) => /^chromium-\d+$/.test(name))
      .sort()
      .reverse()) {
      const binary = join(cache, dir, "chrome-linux64", "chrome");
      if (existsSync(binary)) candidates.push(binary);
    }
  }
  candidates.push("google-chrome", "google-chrome-stable", "chromium", "chromium-browser");
  return candidates.filter((binary) => {
    try {
      return spawnSync(binary, ["--version"], { stdio: "ignore", timeout: 5000 }).status === 0;
    } catch {
      return false;
    }
  });
}

const nap = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
function opensPort(binary) {
  const profile = mkdtempSync(join(tmpdir(), "layout-gate-test-chrome-"));
  const child = spawn(
    binary,
    [
      "--headless=new",
      "--disable-gpu",
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      "about:blank"
    ],
    { stdio: "ignore" }
  );
  const portFile = join(profile, "DevToolsActivePort");
  const deadline = Date.now() + 8000;
  while (Date.now() < deadline && !existsSync(portFile)) nap(100);
  const ok = existsSync(portFile);
  child.kill("SIGKILL");
  nap(100);
  try {
    rmSync(profile, { recursive: true, force: true });
  } catch {
    // A browser still holding its profile is the operating system's to clean up.
  }
  return ok;
}

const CHROME = chromeCandidates().find(opensPort);
assert.ok(CHROME, "a headless Chromium that publishes its debugging port is required");

const BASE = `<!doctype html><html><head><meta charset="utf-8"><style>
html,body{margin:0;padding:0;font:16px/1.4 sans-serif;color:#000;background:#fff}
main{display:block;width:100%;padding:8px;box-sizing:border-box}
h1{font-size:24px;margin:0 0 8px}
button{min-width:44px;min-height:44px}
/*FIXTURE_CSS*/
</style></head><body><main id="content"><h1>Compliant</h1><p>ordinary line of text that is wide and normal.</p><!--FIXTURE--></main></body></html>`;

function fixture(markup = "", css = "") {
  const dir = mkdtempSync(join(tmpdir(), "layout-gate-fixture-"));
  writeFileSync(
    join(dir, "index.html"),
    BASE.replace("/*FIXTURE_CSS*/", css).replace("<!--FIXTURE-->", markup)
  );
  return dir;
}

function runGate(dir, args = []) {
  const run = spawnSync(process.execPath, [GATE, dir, ...args], {
    encoding: "utf8",
    timeout: 120000,
    env: { ...process.env, CHROME }
  });
  assert.equal(run.error, undefined, "the gate must finish without a spawn error");
  return run;
}

test("compliant fixture is green, including the single-cell flags", () => {
  const run = runGate(fixture(), ["-w", "390", "--height", "844"]);
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.match(run.stdout, /0 failure\(s\)/);
});

test("vertical-text fixture is red on V", () => {
  const dir = fixture(
    '<p class="v">Summrise</p>',
    ".v{display:inline-block;width:1px;line-height:1;word-break:break-all;font-size:16px}"
  );
  const run = runGate(dir, ["390"]);
  assert.equal(run.status, 1, run.stdout + run.stderr);
  assert.match(run.stdout, /V=.*\.v\[/);
  assert.match(run.stdout, /SHOT /);
});

test("overlapping text fixture is red on X", () => {
  const dir = fixture(
    '<span style="position:absolute;left:20px;top:100px">overlapping alpha</span>' +
      '<span style="position:absolute;left:40px;top:110px">overlapping beta</span>'
  );
  const run = runGate(dir, ["390"]);
  assert.equal(run.status, 1, run.stdout + run.stderr);
  assert.match(run.stdout, /X=.* x .*/);
});

test("sub-40px tap target fixture is red on T", () => {
  const dir = fixture(
    '<button style="min-width:0;min-height:0;width:32px;height:32px">x</button>'
  );
  const run = runGate(dir, ["390"]);
  assert.equal(run.status, 1, run.stdout + run.stderr);
  assert.match(run.stdout, /T=.*button\[[^\]]*32x32/);
});

test("the original h1 check is still enforced", () => {
  const dir = fixture("<h1>Second</h1>");
  const run = runGate(dir, ["390"]);
  assert.equal(run.status, 1, run.stdout + run.stderr);
  assert.match(run.stdout, /h1=2/);
});

test("the original document-width check is still enforced", () => {
  const dir = fixture('<div style="width:800px">wide</div>');
  const run = runGate(dir, ["390"]);
  assert.equal(run.status, 1, run.stdout + run.stderr);
  assert.match(run.stdout, /overflow \d+>390/);
});

// A disclosure's body is inert until it is opened. The gate must not report its scroll box (the
// console's `div.machine-pop` artifact) or any of its hidden text/tap targets; opening the very same
// fixture must still be red, so this is a visibility test and not a blanket selector exclusion.
const DISCLOSURE = (open) =>
  `<details class="machine-menu"${open ? " open" : ""}>
     <summary>Machines</summary>
     <div class="machine-pop" style="overflow-y:auto;max-height:56px;width:200px">
       <button style="width:240px;min-width:44px;min-height:44px">a machine name that is wide</button>
     </div>
   </details>`;
const DISCLOSURE_CSS =
  ".machine-menu>summary{display:flex;align-items:center;min-width:44px;min-height:44px}";

test("closed disclosure popover is green, and the same popover open is red on P", () => {
  const closed = runGate(fixture(DISCLOSURE(false), DISCLOSURE_CSS), ["390"]);
  assert.equal(closed.status, 0, closed.stdout + closed.stderr);
  assert.match(closed.stdout, /0 failure\(s\)/);
  const opened = runGate(fixture(DISCLOSURE(true), DISCLOSURE_CSS), ["390"]);
  assert.equal(opened.status, 1, opened.stdout + opened.stderr);
  assert.match(opened.stdout, /panes=.*machine-pop/);
});

// An unfocused skip link is parked off screen by transform/opacity-free CSS; it is not body text and
// must not create a fake flow spill. Once focused it is genuinely visible and is measured normally —
// a correctly sized focused skip link stays green, an undersized one would be caught by T.
const SKIP_CSS = [
  ".skip-link{position:fixed;left:8px;top:8px;transform:translateY(-200%);display:inline-flex;",
  "align-items:center;box-sizing:border-box;min-width:44px;min-height:44px;padding:4px 8px}",
  // Headless Chrome reports document.hasFocus() === false, so :focus never matches here; the
  // `.focused` class mirrors the real `:focus` rule and lets the fixture measure that visual state.
  ".skip-link:focus,.skip-link.focused{transform:translateY(0)}",
  "main{padding-top:72px}"
].join("");
const SKIP_MARKUP = (focus) =>
  `<a class="skip-link${focus ? " focused" : ""}" href="#main">Skip to content</a>` +
  (focus ? "<script>document.querySelector('.skip-link').focus()</script>" : "");

test("unfocused skip link is green: off-screen fixed content is not visible body text", () => {
  const run = runGate(fixture(SKIP_MARKUP(false), SKIP_CSS), ["390"]);
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.match(run.stdout, /0 failure\(s\)/);
});

test("focused skip link is green: visible content is still measured, not excluded", () => {
  const run = runGate(fixture(SKIP_MARKUP(true), SKIP_CSS), ["390"]);
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.match(run.stdout, /0 failure\(s\)/);
});
