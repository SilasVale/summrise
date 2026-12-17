// Regressions for the static no-console gate. Every case builds a small private `--root` fixture
// (never the real tree) and proves one rule, the allowlist scope or the fixture exemption; the
// final test runs the gate on the repository itself.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { checkNoConsole, RULES } from "./check-no-console.mjs";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));
const script = fileURLToPath(new URL("./check-no-console.mjs", import.meta.url));

// A minimal tree with one harmless file in every scanned surface (plus the cargo manifest).
const CLEAN = {
  "device/device/src/main.rs": 'fn main() {\n    println!("the local page is served on loopback");\n}\n',
  "device/device/src/entry/mcp/tool.rs": "pub fn serve() {}\n",
  "device/console-page/web/src/local/LocalApp.tsx":
    'export function LocalApp() {\n  return <main>Machine</main>;\n}\n',
  "device/console-page/web/dist/index.html":
    '<!doctype html><html lang="en"><head><title>Summrise</title></head><body><main>Machine</main></body></html>\n',
  "device/desktop-electron/src/main.ts": 'export const tray = "icon.ico";\n',
  "landing/public/index.html": '<!doctype html><html lang="en"><head><title>Summrise</title></head><body><main>Local first.</main></body></html>\n',
  ".github/workflows/ci.yml":
    "jobs:\n  device:\n    steps:\n      - run: node scripts/check-no-console.mjs\n",
  "device/Cargo.toml": '[workspace]\nmembers = ["device", "console-page", "console-logic"]\n',
  "packaging/README.md": "materials notes; no retired references\n"
};

function withFixture(files, run) {
  const root = mkdtempSync(join(tmpdir(), "no-console-"));
  try {
    for (const [rel, content] of Object.entries(files)) {
      const target = join(root, rel);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, content);
    }
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function runCli(root, ...args) {
  return spawnSync(process.execPath, [script, "--root", root, ...args], {
    cwd: repoRoot,
    encoding: "utf8"
  });
}

test("a clean fixture passes, and --root is honoured by the CLI", () => {
  withFixture(CLEAN, (root) => {
    const result = checkNoConsole({ root });
    assert.equal(result.rules, 5);
    assert.deepEqual(result.violations, []);
    assert.equal(result.filesScanned, Object.keys(CLEAN).length);
    assert.equal(result.strictAllowlist, false, "a fixture root is not held to the repository allowlist");

    // The repository allowlist does not match this fixture, so nothing is exempted there.
    assert.equal(result.allowlisted.length, 0);
    assert.ok(result.unusedAllowlist.length > 0, "fixture roots report unused entries without failing");

    const run = runCli(root);
    assert.equal(run.status, 0, run.stdout + run.stderr);
    assert.match(
      run.stdout,
      /no-console: ok — 9 files scanned across 11 surfaces, 5 rules, 0 violations, 0 allowlist exemption\(s\) used/
    );
  });
});

// [label, added/overridden files, expected rule id]
const VIOLATIONS = [
  [
    "public console origin",
    { "device/device/src/config.ts": 'export const ORIGIN = "https://console.saisi.online/";\n' },
    "public-console-origin"
  ],
  [
    "retired console service",
    { "device/device/src/new_service.rs": 'const BIN: &str = "summrise-console";\n' },
    "retired-console-service"
  ],
  [
    "operator login route",
    { "device/console-page/web/src/NewThing.tsx": 'export const call = () => fetch("/auth");\n' },
    "operator-login-route"
  ],
  [
    "operator token / cookie / login link",
    { "device/device/src/new_store.rs": 'const COOKIE: &str = "summrise_entry";\n' },
    "operator-auth"
  ],
  [
    "old operator sign-in UI",
    { "device/console-page/web/src/NewPage.tsx": 'export const title = "Sign in to the console";\n' },
    "operator-login-ui"
  ],
  [
    "retired console service path",
    { "device/console/src/lib.rs": "pub fn old_service() {}\n" },
    "retired-console-path"
  ],
  [
    "retired console workspace member",
    { "device/Cargo.toml": '[workspace]\nmembers = ["device", "summrise-console"]\n' },
    "retired-console-workspace"
  ]
];

for (const [label, extra, ruleId] of VIOLATIONS) {
  test(`FAIL mutation: ${label} fails with the ${ruleId} rule`, () => {
    withFixture({ ...CLEAN, ...extra }, (root) => {
      const result = checkNoConsole({ root });
      const hit = result.violations.find((violation) => violation.rule === ruleId);
      assert.ok(hit, `expected a ${ruleId} violation, got:\n${JSON.stringify(result.violations, null, 2)}`);
      assert.ok(hit.line >= 1, "violation carries a line number");
      assert.ok(hit.excerpt.length > 0, "violation carries an excerpt");

      const run = runCli(root);
      assert.equal(run.status, 1, run.stdout + run.stderr);
      assert.match(run.stderr, new RegExp(`FAIL ${ruleId} `));
      assert.match(run.stderr, /no-console: \d+ violation\(s\) in \d+ files scanned/);
    });
  });
}

test("the rule boundaries stay narrow: page/logic crates, /api/authorize and non-UI prose pass", () => {
  withFixture(
    {
      ...CLEAN,
      "device/device/src/uses_page_crates.rs":
        'const PAGE: &str = "summrise-console-page";\nconst LOGIC: &str = "summrise-console-logic";\n',
      "device/console-page/web/src/local/client.ts": 'export const url = "/api/authorize";\n',
      "device/device/src/runtime_note.rs": '// Sign in to the console is a legacy hub-entry sentence; this file is not a UI surface.\n'
    },
    (root) => {
      const result = checkNoConsole({ root });
      assert.deepEqual(result.violations, []);
      assert.equal(result.filesScanned, Object.keys(CLEAN).length + 3);
    }
  );
});

test("test files and fixture directories are outside every rule", () => {
  withFixture(
    {
      ...CLEAN,
      "device/console-page/web/src/thing.test.ts":
        'export const fixture = "https://console.saisi.online/";\n',
      "device/device/src/fixtures/retired.rs": 'const OLD: &str = "console.saisi.online";\n',
      "device/device/src/test_support.rs": 'const COOKIE: &str = "summrise_entry";\n'
    },
    (root) => {
      const result = checkNoConsole({ root });
      assert.deepEqual(result.violations, []);
      assert.equal(result.filesScanned, Object.keys(CLEAN).length + 3);
    }
  );
});

test("allowlisted legacy hub-entry files are exempt and the exemption is counted", () => {
  withFixture(
    {
      ...CLEAN,
      "device/device/src/entry/auth.rs":
        'pub const ROUTE: &str = "/auth";\npub const COOKIE: &str = "summrise_entry";\n'
    },
    (root) => {
      const result = checkNoConsole({ root });
      assert.deepEqual(result.violations, []);

      const route = result.allowlisted.find(
        (entry) => entry.rule === "operator-login-route" && entry.files === 1 && entry.hits === 1
      );
      assert.ok(route, `expected the entry/auth.rs route exemption, got ${JSON.stringify(result.allowlisted)}`);
      const cookie = result.allowlisted.find(
        (entry) => entry.rule === "operator-auth" && entry.files === 1 && entry.hits === 1
      );
      assert.ok(cookie, `expected the entry/auth.rs cookie exemption, got ${JSON.stringify(result.allowlisted)}`);

      // Other allowlist entries matched nothing here; a fixture root reports them without failing.
      assert.ok(result.unusedAllowlist.length > 0);
      assert.ok(result.unusedAllowlist.every((entry) => entry.match.length > 0));

      const run = runCli(root, "--verbose");
      assert.equal(run.status, 0, run.stdout + run.stderr);
      assert.match(run.stdout, /allowlist exemptions used:/);
      assert.match(run.stdout, /operator-login-route — 1 match\(es\) in 1 file\(s\)/);
    }
  );
});

test("the allowlist is scoped: entry/mcp and non-allowlisted page modules stay guarded", () => {
  withFixture(
    {
      ...CLEAN,
      "device/device/src/entry/mcp/evil.rs": 'pub const ROUTE: &str = "/auth";\n',
      "device/console-page/web/src/local/Evil.tsx": 'export const title = "Sign in to the console";\n'
    },
    (root) => {
      const result = checkNoConsole({ root });
      const rules = result.violations.map((violation) => violation.rule).sort();
      assert.deepEqual(rules, ["operator-login-route", "operator-login-ui"]);
      assert.equal(result.allowlisted.length, 0, "no allowlist exemption may cover these files");
    }
  );
});

test("the legacy realm and store-prefix uses of summrise-console are masked, not exempt", () => {
  withFixture(
    {
      ...CLEAN,
      "device/device/src/http/auth_text.rs":
        'const REALM: &str = "Bearer realm=\\"summrise-console\\"";\nconst PREFIX: &str = "summrise-console: warning";\n'
    },
    (root) => {
      assert.deepEqual(checkNoConsole({ root }).violations, []);
    }
  );
  withFixture(
    {
      ...CLEAN,
      "device/device/src/http/auth_text.rs": 'const BIN: &str = "summrise-console";\n'
    },
    (root) => {
      const result = checkNoConsole({ root });
      assert.equal(result.violations.length, 1);
      assert.equal(result.violations[0].rule, "retired-console-service");
    }
  );
});

test("the repository tree passes with zero violations and no stale allowlist entries", () => {
  const result = checkNoConsole();
  assert.equal(result.rules, 5);
  assert.equal(result.strictAllowlist, true);
  assert.deepEqual(result.violations, [], JSON.stringify(result.violations, null, 2));
  assert.deepEqual(result.unusedAllowlist, [], "remove stale allowlist entries (or re-scope them)");
  assert.ok(result.allowlisted.length > 0, "the retained legacy hub-entry exemptions are actually used");
  assert.ok(result.filesScanned > 900, `expected the full active tree, scanned ${result.filesScanned} files`);
});
