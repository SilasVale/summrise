// The doc-gate map's own regressions: classification, command parsing, wiring, and the two
// directions the map asserts (a named path exists, a named gate is wired).
import assert from "node:assert/strict";
import test from "node:test";

import {
  buildMap,
  classifySpan,
  gateSignatures,
  inlineSpans,
  isWired,
  lineNumbers,
  parseCommand,
  pathExists,
  shellCommands,
  workflowCommands
} from "./doc-gate-map.mjs";

test("inline spans keep document order and line numbers count every occurrence", () => {
  const text = "a `x` b\n`x` c `y`";
  assert.deepEqual(inlineSpans(text), ["x", "x", "y"]);
  assert.deepEqual(lineNumbers(text, "x"), { lines: [1, 2], more: 0 });
  assert.deepEqual(lineNumbers(text, "x", 1), { lines: [1], more: 1 });
});

test("routes, identifiers and MCP tool names are skipped, not mistaken for paths", () => {
  for (const token of ["/panel", "#home", "terminal", "tools/list", "tools/call", "prefers-reduced-motion"]) {
    assert.equal(classifySpan("AGENTS.md", token).kind, "skip", token);
  }
});

test("a bare filename is a path only when it exists at the repository root", () => {
  assert.equal(classifySpan("docs/PRODUCT.md", "README.md").target, "README.md");
  assert.equal(classifySpan("docs/PRODUCT.md", "NOT-A-FILE.md").kind, "ambiguous");
});

test("aliases resolve the doc's short name to the real path", () => {
  assert.equal(classifySpan("AGENTS.md", "ci.yml").target, ".github/workflows/ci.yml");
  assert.equal(classifySpan("AGENTS.md", "Rail.tsx").target, "device/console-page/web/src/Rail.tsx");
  assert.equal(classifySpan("AGENTS.md", "check-architecture").target, "scripts/check-architecture.mjs");
});

test("a command chain carries the directory across cd and &&", () => {
  const parts = parseCommand("cd device/console-page/web && npm ci && npm test");
  assert.deepEqual(parts.map((part) => part.op), ["cd", "npm-ci", "npm-script"]);
  assert.equal(parts[1].cwd, "device/console-page/web");
  assert.equal(parts[2].cwd, "device/console-page/web");
  assert.equal(parts[2].script, "test");
});

test("workflow commands come from run values, never from comments", () => {
  const workflow = [
    "jobs:",
    "  a:",
    "    steps:",
    "      - name: one",
    "        run: node scripts/x.mjs",
    "      - name: two",
    "        run: |",
    "          set -e",
    "          cargo test -p foo",
    "      # run: node commented.mjs"
  ].join("\n");
  const commands = workflowCommands(workflow);
  assert.match(commands, /node scripts\/x\.mjs/);
  assert.match(commands, /cargo test -p foo/);
  assert.doesNotMatch(commands, /commented/);
});

test("check.sh command lines count, its comments do not", () => {
  const commands = shellCommands("# node scripts/hidden.mjs\nnode scripts/run.mjs\n");
  assert.match(commands, /scripts\/run\.mjs/);
  assert.doesNotMatch(commands, /hidden/);
});

test("wiring matches text signatures and package regexes, and rejects a real miss", () => {
  const commands = "cargo test --no-fail-fast -p summrise-console-page -p summrise-device";
  assert.equal(isWired([{ kind: "text", value: "summrise-console-page" }], commands), true);
  assert.equal(isWired([{ kind: "regex", value: "(^|\\s)-p\\s+summrise-console-page(\\s|$)" }], commands), true);
  assert.equal(isWired([{ kind: "regex", value: "(^|\\s)-p\\s+summrise-console(\\s|$)" }], commands), false);
  assert.equal(isWired([{ kind: "text", value: "old-screenshot.mjs" }], commands), false);
});

test("gate signatures are derived from the command's own words", () => {
  assert.equal(isWired(gateSignatures(parseCommand("npm run gate:local")), "run: npm run gate:local"), true);
  assert.equal(isWired(gateSignatures(parseCommand("npm run gate:local")), "run: npm run gate:old"), false);
  assert.equal(isWired(gateSignatures(parseCommand("npm test")), "run: npm test"), true);
  assert.equal(
    isWired(gateSignatures(parseCommand("cargo test -p summrise-console-page")), "cargo test -p summrise-console-page"),
    true
  );
});

test("the map holds on the real docs, and a synthetic miss is a failure", () => {
  const { rows } = buildMap();
  assert.deepEqual(rows.filter((row) => row.exists === false), []);

  const synthetic = buildMap({
    sources: [{ doc: "AGENTS.md", text: "`scripts/layout-gate.mjs` and `no/such/path.mjs`" }],
    wiring: "node scripts/layout-gate.mjs landing/public 390"
  });
  const layout = synthetic.rows.find((row) => row.span === "scripts/layout-gate.mjs");
  const missing = synthetic.rows.find((row) => row.span === "no/such/path.mjs");
  assert.equal(layout.gate, true);
  assert.equal(layout.wired, true);
  assert.equal(missing.exists, false);
});

test("the new static gates must be wired whenever a doc names them", () => {
  const sources = [
    {
      doc: "AGENTS.md",
      text:
        "`node scripts/check-no-console.mjs`, `node scripts/check-brand-assets.mjs` and " +
        "`node --test scripts/check-no-console.test.mjs`, plus `node --test landing/check.test.mjs`"
    }
  ];
  const unwired = buildMap({ sources, wiring: "run: node scripts/other.mjs" });
  assert.equal(unwired.rows.filter((row) => row.gate).length, 4);
  assert.equal(unwired.rows.filter((row) => row.gate && !row.wired).length, 4);

  const wired = buildMap({
    sources,
    wiring: [
      "run: node scripts/check-no-console.mjs",
      "run: node --test scripts/check-no-console.test.mjs",
      "run: node scripts/check-brand-assets.mjs",
      "run: node --test landing/check.test.mjs"
    ].join("\n")
  });
  assert.equal(wired.rows.filter((row) => row.wired).length, 4);
});

test("pathExists is rooted at the repository root", () => {
  assert.equal(pathExists("docs/PRODUCT.md"), true);
  assert.equal(pathExists("docs/NO-SUCH-FILE.md"), false);
});
