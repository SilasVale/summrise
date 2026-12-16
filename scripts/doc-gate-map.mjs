#!/usr/bin/env node
// The doc-gate map: every path the product docs name must exist, and every command they present as
// a gate or a measurement must be wired into CI (`.github/workflows/*.yml`) or replayed by
// `scripts/check.sh`.
//
//   node scripts/doc-gate-map.mjs             # the map and its findings
//   node scripts/doc-gate-map.mjs --verbose   # also print every token deliberately not mapped
//   node scripts/doc-gate-map.mjs --reverse   # also warn about CI gates the docs never mention
//
// Sources are `docs/PRODUCT.md` and `AGENTS.md` (the gate sections). Every inline code span in them
// is either mapped to a reference, skipped with a category, or reported: a new span cannot slip in
// silently. A reference is checked for existence, and a gate for wiring.
//
// Exit codes: 0 the map holds (known, explained gaps are allowed), 1 a named path is missing, a new
// gate is unwired, or a doc reference cannot be classified, 2 bad arguments or unreadable sources.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const repoRoot = fileURLToPath(new URL("../", import.meta.url));
export const DOC_FILES = ["docs/PRODUCT.md", "AGENTS.md"];

// ---------------------------------------------------------------------------
// What the docs name, and how to read it.
// ---------------------------------------------------------------------------

// A path the doc means relative to somewhere other than the repository root. The key is
// `${doc}\0${span}`: the same word can mean different things in different files.
const PATH_ALIASES = new Map([
  [
    "docs/PRODUCT.md\0index.html",
    { target: "landing/public/index.html", note: "the landing site lives in landing/public/" }
  ],
  [
    "docs/PRODUCT.md\0assets/lang-zh.js",
    { glob: "landing/public/assets/lang-zh*.js", note: "the built asset name is content-hashed" }
  ],
  ["AGENTS.md\0ci.yml", { target: ".github/workflows/ci.yml" }],
  ["AGENTS.md\0build-web.sh", { target: "scripts/build-web.sh" }],
  ["AGENTS.md\0Rail.tsx", { target: "device/console-page/web/src/Rail.tsx" }],
  ["AGENTS.md\0dist/index.html", { target: "device/console-page/web/dist/index.html" }],
  ["AGENTS.md\0LOGIC_SOURCE.sha256", { target: "device/console-logic/LOGIC_SOURCE.sha256" }],
  ["AGENTS.md\0check-architecture", { target: "scripts/check-architecture.mjs" }]
]);

// Tokens that begin like a repo path but name something else.
const NOT_REFERENCES = new Map([["tools/list", "MCP tool name, not a path"]]);

// Per-span context the span itself does not carry (a command run from a directory named in the
// sentence around it).
const SPAN_CONTEXT = new Map([
  ["AGENTS.md\0npm ci", { cwd: "device/console-page/web", note: "the page's npm ci" }]
]);

// Paths that are build outputs, not committed files: existence is the wrong question. `producer`
// is the thing that must exist instead, when there is one.
const OUTPUT_ARTIFACTS = new Map([
  [
    "/tmp/console-react-shot/<tag>/",
    {
      producer: "device/console-page/web/scripts/screenshot.mjs",
      note: "written by the screenshot gallery"
    }
  ],
  ["device/target", { producer: null, note: "cargo build output; absent on a clean checkout" }]
]);

// A gate the check knows is not wired, with the reason it is allowed to stay that way. Every entry
// must still match an unwired gate, or it is reported stale (the gap was fixed or renamed).
const KNOWN_UNWIRED = [
  {
    match: "screenshot.mjs",
    reason: "the gallery is for a person to look at; CI cannot judge an image"
  }
];

// Per-span overrides for the two questions the heuristics cannot answer alone.
//   gate: false  this command looks like a gate but is not one (a fallback, a build)
//   gate: true   this span is a measurement even though its words are not check/test/gate
//   wire: [...]  the signatures to look for instead of the derived ones
const GATE_META = new Map([
  [
    "node scripts/check-console-logic.mjs",
    {
      gate: false,
      reason: "fallback inside scripts/build-web.sh for a checkout without cargo"
    }
  ],
  [
    "npm run build",
    { gate: false, reason: "build, not a gate; scripts/build-web.sh --check owns its freshness" }
  ],
  [
    "scripts/layout-gate.mjs",
    { gate: true, wire: [{ kind: "text", value: "scripts/layout-gate.mjs" }] }
  ],
  [
    "device/console-page/web/scripts/screenshot.mjs",
    { gate: true, wire: [{ kind: "text", value: "screenshot.mjs" }] }
  ],
  ["landing/check.mjs", { gate: true, wire: [{ kind: "text", value: "landing/check.mjs" }] }],
  [
    "device/console-page/web/scripts/test-guard.mjs",
    { gate: true, wire: [{ kind: "text", value: "test-guard" }] }
  ],
  [
    "device/console-page/tests/tokens.rs",
    { gate: true, wire: [{ kind: "regex", value: "(^|\\s)-p\\s+summrise-console-page(\\s|$)" }] }
  ],
  [
    "device/console/tests/api_tokens.rs",
    { gate: true, wire: [{ kind: "regex", value: "(^|\\s)-p\\s+summrise-console(\\s|$)" }] }
  ]
]);

const ROOT_PREFIXES = [
  "docs/",
  "device/",
  "scripts/",
  "tools/",
  "landing/",
  ".github/",
  "packaging/",
  "examples/",
  "round18/"
];

const COMMAND_PREFIXES = ["cargo ", "npm ", "node ", "npx ", "cd ", "bash ", "python3 ", "./"];

const CODE_EXTENSION =
  /\.(mjs|js|ts|tsx|rs|sh|py|md|yml|yaml|json|html|css|toml|lock|txt|sha256|ps1|cmd|bash)$/;

const normalise = (text) => text.replace(/\s+/g, " ").trim();

// ---------------------------------------------------------------------------
// Reading the sources.
// ---------------------------------------------------------------------------

export function readSources(root = repoRoot) {
  return DOC_FILES.map((doc) => ({
    doc,
    text: readFileSync(join(root, doc), "utf8")
  }));
}

// Inline code spans, in document order. Fenced blocks are not scanned: the docs use them for the
// model diagram, not for commands.
export function inlineSpans(text) {
  return [...text.matchAll(/`([^`\n]+)`/g)].map((match) => match[1]);
}

// Every 1-based line a span occurs on, capped so a frequently repeated path stays readable.
export function lineNumbers(text, span, cap = 3) {
  const lines = [];
  const needle = `\`${span}\``;
  let from = 0;
  for (;;) {
    const at = text.indexOf(needle, from);
    if (at === -1) break;
    lines.push(text.slice(0, at).split("\n").length);
    from = at + needle.length;
  }
  return { lines: lines.slice(0, cap), more: Math.max(0, lines.length - cap) };
}

// ---------------------------------------------------------------------------
// Classification.
// ---------------------------------------------------------------------------

function isCommandSpan(token) {
  if (token.includes("*")) return false; // a glob is a path reference
  if (COMMAND_PREFIXES.some((prefix) => token.startsWith(prefix))) return true;
  // `scripts/build-web.sh --check` and friends: a path that is invoked with flags.
  return /^(scripts|device|tools|landing)\/\S+\s+--/.test(token);
}

function isPathSpan(token) {
  if (token.startsWith("./")) return true;
  if (ROOT_PREFIXES.some((prefix) => token.startsWith(prefix))) return true;
  return token.includes("/") && CODE_EXTENSION.test(token);
}

function stripPath(token) {
  return token.replace(/[;,.]$/, "").replace(/\/+$/, "");
}

// One inline span -> a reference, a skip with a reason, or an ambiguity to report.
export function classifySpan(doc, token, root = repoRoot) {
  const key = `${doc}\0${token}`;
  if (NOT_REFERENCES.has(token)) return { kind: "skip", reason: NOT_REFERENCES.get(token) };
  const alias = PATH_ALIASES.get(key) || PATH_ALIASES.get(token);
  if (alias) {
    return {
      kind: "path",
      target: alias.target || null,
      glob: alias.glob || null,
      note: alias.note || null
    };
  }
  if (OUTPUT_ARTIFACTS.has(token)) {
    const artifact = OUTPUT_ARTIFACTS.get(token);
    return { kind: "artifact", output: true, producer: artifact.producer, note: artifact.note };
  }
  if (token.startsWith("/") || token.startsWith("#")) {
    return { kind: "skip", reason: "route or address, not a filesystem path" };
  }
  if (isCommandSpan(token)) return { kind: "command", parts: parseCommand(token) };
  if (isPathSpan(token)) {
    return { kind: "path", target: stripPath(token), glob: token.includes("*") ? stripPath(token) : null };
  }
  if (token.includes(" ")) return { kind: "skip", reason: "prose or YAML fragment" };
  if (!token.includes("/")) {
    if (CODE_EXTENSION.test(token)) {
      if (pathExists(token, root)) return { kind: "path", target: token };
      return { kind: "ambiguous", reason: "bare filename: add an alias or a skip reason" };
    }
    return { kind: "skip", reason: "identifier, noun or runner label" };
  }
  return { kind: "skip", reason: "fragment, not a repo reference" };
}

// A command chain (`cd x && npm ci && npm test`) as its parts, each with the directory it runs in.
export function parseCommand(token) {
  const parts = [];
  let cwd = ".";
  for (const raw of token.split(/\s*&&\s*/)) {
    const part = raw.trim();
    if (!part) continue;
    if (part.startsWith("cd ")) {
      cwd = part.slice(3).trim();
      parts.push({ op: "cd", cwd, raw: part });
      continue;
    }
    const words = part.split(/\s+/);
    if (words[0] === "npm" && words[1] === "ci") {
      parts.push({ op: "npm-ci", cwd, raw: part });
    } else if (words[0] === "npm" && words[1] === "run") {
      parts.push({ op: "npm-script", script: words[2], cwd, raw: part });
    } else if (words[0] === "npm" && words[1] === "test") {
      parts.push({ op: "npm-script", script: "test", cwd, raw: part });
    } else if (words[0] === "npx") {
      parts.push({ op: "npx", package: words[1], cwd, raw: part });
    } else if (words[0] === "node") {
      const script = words.slice(1).find((word) => !word.startsWith("-"));
      parts.push({ op: "node", script, cwd, raw: part });
    } else if (words[0] === "cargo" && words[1] === "test") {
      const pkg = words.indexOf("-p") === -1 ? null : words[words.indexOf("-p") + 1];
      const manifestAt = words.indexOf("--manifest-path");
      parts.push({
        op: "cargo-test",
        package: pkg,
        manifest: manifestAt === -1 ? "device/Cargo.toml" : words[manifestAt + 1],
        cwd,
        raw: part
      });
    } else if (words[0] === "cargo" && words[1] === "run") {
      const pkg = words.indexOf("-p") === -1 ? null : words[words.indexOf("-p") + 1];
      const manifestAt = words.indexOf("--manifest-path");
      const sub = words.indexOf("--") === -1 ? null : words[words.indexOf("--") + 1];
      parts.push({
        op: "cargo-run",
        package: pkg,
        manifest: manifestAt === -1 ? null : words[manifestAt + 1],
        sub,
        cwd,
        raw: part
      });
    } else if (words[0] === "cargo" && words[1] === "xwin") {
      parts.push({ op: "cargo-xwin", cwd, raw: part });
    } else {
      parts.push({ op: "path", target: stripPath(words[0]), args: words.slice(1), cwd, raw: part });
    }
  }
  return parts;
}

// ---------------------------------------------------------------------------
// Existence.
// ---------------------------------------------------------------------------

function globExists(pattern, root) {
  const slash = pattern.lastIndexOf("/");
  const dir = slash === -1 ? "." : pattern.slice(0, slash);
  const name = slash === -1 ? pattern : pattern.slice(slash + 1);
  const fullDir = join(root, dir);
  if (!existsSync(fullDir)) return false;
  const source = name.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*");
  return readdirSync(fullDir).some((entry) => new RegExp(`^${source}$`).test(entry));
}

export function pathExists(target, root = repoRoot) {
  return existsSync(join(root, target));
}

let cargoPackageCache = null;
function cargoPackages(root) {
  if (root === repoRoot && cargoPackageCache) return cargoPackageCache;
  const names = new Set();
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (["target", "node_modules", ".git"].includes(entry.name)) continue;
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.name === "Cargo.toml") {
        const text = readFileSync(path, "utf8");
        const name = text.match(/^\[package\][\s\S]*?^name\s*=\s*"([^"]+)"/m);
        if (name) names.add(name[1]);
      }
    }
  };
  walk(join(root, "device"));
  if (root === repoRoot) cargoPackageCache = names;
  return names;
}

function npmScripts(webDir) {
  return JSON.parse(readFileSync(join(webDir, "package.json"), "utf8")).scripts || {};
}

// One part -> { ok, detail }. A command exists when the file or package it names exists.
export function partExists(part, root = repoRoot, context = {}) {
  const cwd = join(root, part.cwd || ".");
  switch (part.op) {
    case "cd":
      return { ok: existsSync(join(root, part.cwd)), detail: part.cwd };
    case "npm-ci":
      return { ok: existsSync(join(cwd, "package-lock.json")), detail: "package-lock.json" };
    case "npm-script": {
      const scripts = npmScripts(join(root, "device/console-page/web"));
      return {
        ok: Object.hasOwn(scripts, part.script || ""),
        detail: `web script ${part.script}`
      };
    }
    case "npx": {
      const manifest = join(root, "tools/playwright/package.json");
      if (!existsSync(manifest)) return { ok: false, detail: "tools/playwright/package.json" };
      const pkg = JSON.parse(readFileSync(manifest, "utf8"));
      const deps = { ...pkg.dependencies, ...pkg.devDependencies };
      return { ok: Object.hasOwn(deps, part.package || ""), detail: `tools/playwright depends on ${part.package}` };
    }
    case "node":
      return { ok: part.script ? pathExists(part.script, root) : false, detail: part.script || "no script" };
    case "cargo-test": {
      const packages = context.cargoPackages || cargoPackages(root);
      if (part.package) return { ok: packages.has(part.package), detail: `package ${part.package}` };
      return { ok: pathExists(part.manifest, root), detail: part.manifest };
    }
    case "cargo-run": {
      const packages = context.cargoPackages || cargoPackages(root);
      const ok = (!part.manifest || pathExists(part.manifest, root)) && (!part.package || packages.has(part.package));
      return { ok, detail: `${part.package || "package"}${part.manifest ? ` in ${part.manifest}` : ""}` };
    }
    case "cargo-xwin":
      return { ok: pathExists("device/Cargo.toml", root), detail: "device workspace" };
    case "path":
      return { ok: pathExists(part.target, root), detail: part.target };
    default:
      return { ok: false, detail: `unknown part ${part.op}` };
  }
}

// ---------------------------------------------------------------------------
// Wiring.
// ---------------------------------------------------------------------------

// All `run:` values of every workflow, flattened to text. Comments are not commands: a gate named
// only in a YAML comment is not wired.
export function workflowCommands(text) {
  const lines = text.split("\n");
  const commands = [];
  for (let index = 0; index < lines.length; index += 1) {
    const match = lines[index].match(/^(\s*)(?:-\s+)?run:\s*(.*)$/);
    if (!match) continue;
    const indent = match[1].length;
    const value = match[2].trim();
    if (value === "" || /^[|>][-+]?$/.test(value)) {
      const block = [];
      let cursor = index + 1;
      let blockIndent = null;
      for (; cursor < lines.length; cursor += 1) {
        const line = lines[cursor];
        if (line.trim() === "") {
          block.push("");
          continue;
        }
        const lineIndent = line.match(/^\s*/)[0].length;
        if (lineIndent <= indent) break;
        if (blockIndent === null) blockIndent = lineIndent;
        block.push(line.slice(Math.min(blockIndent, lineIndent)));
      }
      commands.push(block.join("\n"));
      index = cursor - 1;
    } else {
      commands.push(value.replace(/^["']|["']$/g, ""));
    }
  }
  return commands.join("\n");
}

// check.sh is itself a gate runner: its command lines count, its comments do not.
export function shellCommands(text) {
  return text
    .split("\n")
    .filter((line) => !/^\s*#/.test(line))
    .join("\n");
}

export function wiringText(root = repoRoot) {
  const workflowsDir = join(root, ".github/workflows");
  const workflows = readdirSync(workflowsDir)
    .filter((name) => name.endsWith(".yml") || name.endsWith(".yaml"))
    .sort()
    .map((name) => workflowCommands(readFileSync(join(workflowsDir, name), "utf8")));
  const checkSh = shellCommands(readFileSync(join(root, "scripts/check.sh"), "utf8"));
  return normalise([...workflows, checkSh].join("\n"));
}

export function isWired(signatures, commandsText) {
  return signatures.some((signature) =>
    signature.kind === "text"
      ? commandsText.includes(normalise(signature.value))
      : new RegExp(signature.value).test(commandsText)
  );
}

// The gate parts of a command, with the signature that proves each is wired.
export function gateSignatures(parts) {
  const signatures = [];
  for (const part of parts) {
    if (part.op === "npm-script" && ["typecheck", "test", "gate:browser", "gate:device"].includes(part.script)) {
      signatures.push({ kind: "text", value: part.script === "test" ? "npm test" : `npm run ${part.script}` });
    } else if (part.op === "cargo-test" && part.package) {
      signatures.push({ kind: "regex", value: `(^|\\s)-p\\s+${part.package}(\\s|$)` });
    } else if (part.op === "cargo-test" && part.manifest) {
      signatures.push({ kind: "text", value: part.manifest });
    } else if (part.op === "cargo-run" && part.package && part.sub) {
      signatures.push({ kind: "text", value: `${part.package} -- ${part.sub}` });
    } else if (part.op === "cargo-xwin") {
      signatures.push({ kind: "text", value: "xwin check" });
    } else if (part.op === "node" && part.script) {
      signatures.push({ kind: "text", value: part.script });
    } else if (part.op === "path" && part.args.length) {
      signatures.push({ kind: "text", value: `${part.target.split("/").pop()} ${part.args.join(" ")}` });
    }
  }
  return signatures;
}

export function commandIsGate(parts) {
  return parts.some(
    (part) =>
      (part.op === "npm-script" && ["typecheck", "test", "gate:browser", "gate:device"].includes(part.script)) ||
      part.op === "cargo-test" ||
      part.op === "cargo-xwin" ||
      (part.op === "cargo-run" && part.sub === "console-logic") ||
      (part.op === "node" &&
        ["scripts/layout-gate.mjs", "landing/check.mjs", "device/console-page/web/scripts/screenshot.mjs"].includes(
          part.script
        )) ||
      (part.op === "path" && part.args.includes("--check"))
  );
}

// ---------------------------------------------------------------------------
// The map.
// ---------------------------------------------------------------------------

export function buildMap({ root = repoRoot, sources = readSources(root), wiring = wiringText(root) } = {}) {
  const rows = [];
  const skipped = [];
  const warnings = [];
  const context = { cargoPackages: cargoPackages(root) };
  for (const { doc, text } of sources) {
    const seen = new Set();
    for (const span of inlineSpans(text)) {
      if (seen.has(span)) continue;
      seen.add(span);
      const where = lineNumbers(text, span);
      const location = `${doc}:${where.lines.join(",")}${where.more ? `+${where.more}` : ""}`;
      const classification = classifySpan(doc, span, root);
      if (classification.kind === "skip") {
        skipped.push({ location, span, reason: classification.reason });
        continue;
      }
      if (classification.kind === "ambiguous") {
        warnings.push(`${location}: \`${span}\` is ${classification.reason}`);
        continue;
      }
      const meta = GATE_META.get(span) || {};
      const row = {
        location,
        firstLine: where.lines[0] || 0,
        doc,
        span,
        kind: classification.kind,
        target: classification.target || null,
        glob: classification.glob || null,
        note: classification.note || null,
        exists: true,
        existsDetail: [],
        gate: false,
        wired: null,
        wireSignatures: [],
        knownUnwired: null,
        reason: meta.reason || null
      };
      if (classification.kind === "path") {
        if (classification.glob) {
          row.exists = globExists(classification.glob, root);
          row.existsDetail.push(classification.glob);
        } else if (classification.target) {
          row.exists = pathExists(classification.target, root);
          row.existsDetail.push(classification.target);
        }
        if (row.note) row.existsDetail.push(row.note);
        row.kind = row.target && /\.(mjs|js|sh|py)$/.test(row.target) ? "script" : "path";
        if (row.glob) row.kind = "path";
        if (row.target && /(^|\/)tests?\//.test(row.target) && row.target.endsWith(".rs")) row.kind = "test";
        if (row.target && (row.target.endsWith(".sha256") || row.target.includes("/dist/"))) row.kind = "artifact";
      } else if (classification.kind === "artifact") {
        row.kind = "artifact";
        row.exists = "n/a";
        row.existsDetail.push(classification.note || "build output");
        if (classification.producer) {
          const producerExists = pathExists(classification.producer, root);
          row.existsDetail.push(`producer ${producerExists ? "exists" : "MISSING"}: ${classification.producer}`);
        }
      } else if (classification.kind === "command") {
        row.kind = "command";
        const spanContext = SPAN_CONTEXT.get(`${doc}\0${span}`);
        if (spanContext) {
          for (const part of classification.parts) {
            if (part.cwd === ".") part.cwd = spanContext.cwd;
          }
          row.existsDetail.push(spanContext.note);
        }
        const results = classification.parts.map((part) => ({ part, result: partExists(part, root, context) }));
        row.exists = results.every(({ result }) => result.ok);
        row.existsDetail = results.map(({ part, result }) => `${result.ok ? "ok" : "missing"}: ${result.detail}`);
        row.gate = meta.gate === undefined ? commandIsGate(classification.parts) : meta.gate;
        row.wireSignatures = meta.wire || gateSignatures(classification.parts);
      }
      if (meta.gate !== undefined) row.gate = meta.gate;
      if (meta.wire) row.wireSignatures = meta.wire;
      if (meta.gate === false && meta.reason) row.existsDetail.push(`not a gate: ${meta.reason}`);
      if (row.gate) {
        row.wired = isWired(row.wireSignatures, wiring);
        if (!row.wired) {
          const known = KNOWN_UNWIRED.find((entry) => span.includes(entry.match) || row.wireSignatures.some((signature) => signature.value.includes(entry.match)));
          if (known) {
            row.knownUnwired = known.reason;
          } else {
            row.wired = false;
          }
        }
      }
      rows.push(row);
    }
  }
  rows.sort(
    (a, b) =>
      DOC_FILES.indexOf(a.doc) - DOC_FILES.indexOf(b.doc) ||
      a.firstLine - b.firstLine ||
      a.span.localeCompare(b.span)
  );
  const staleKnown = KNOWN_UNWIRED.filter(
    (entry) => !rows.some((row) => row.knownUnwired === entry.reason)
  );
  return { rows, skipped, warnings, staleKnown };
}

export function formatMap(rows) {
  const cell = (text) => String(text).replace(/\|/g, "\\|");
  const lines = ["| doc location | named reference | type | exists | in CI |", "|---|---|---|---|---|"];
  for (const row of rows) {
    const exists =
      row.exists === "n/a"
        ? `n/a (${row.existsDetail.join("; ")})`
        : row.exists
          ? `yes${row.existsDetail.length ? ` (${row.existsDetail.join("; ")})` : ""}`
          : `NO (${row.existsDetail.join("; ")})`;
    let wired = "n/a";
    if (row.gate) {
      if (row.wired) wired = "yes";
      else if (row.knownUnwired) wired = `no (known: ${row.knownUnwired})`;
      else wired = "NO";
    }
    lines.push(
      `| ${cell(row.location)} | ${cell(`\`${row.span}\``)} | ${row.kind} | ${cell(exists)} | ${cell(wired)} |`
    );
  }
  return lines.join("\n");
}

// CI gates the docs never mention, as a warning. PRODUCT.md is a product statement, not a CI
// index, so this is informational by design.
export function reverseGaps(sources, wiring) {
  const scriptPattern = /(?:^|\s)((?:\.\/)?(?:scripts|landing|tools|device)\/[\w./-]+\.(?:mjs|js|sh|py))/g;
  const seen = new Set();
  for (const match of wiring.matchAll(scriptPattern)) {
    seen.add(match[1].replace(/^\.\//, ""));
  }
  const mentioned = (script) => {
    const base = script.split("/").pop();
    const stem = base.replace(/\.(mjs|js|sh|py)$/, "");
    return sources.some(
      (source) => source.text.includes(script) || source.text.includes(base) || source.text.includes(stem)
    );
  };
  return [...seen]
    .filter((script) => !script.includes("/target/"))
    .filter((script) => !mentioned(script))
    .sort();
}

function parseArguments(argv) {
  const options = { verbose: false, reverse: false };
  for (const argument of argv) {
    if (argument === "--verbose") options.verbose = true;
    else if (argument === "--reverse") options.reverse = true;
    else if (argument === "-h" || argument === "--help") options.help = true;
    else throw new Error(`unknown argument: ${argument}`);
  }
  return options;
}

function usage() {
  console.log(
    [
      "usage: node scripts/doc-gate-map.mjs [--verbose] [--reverse]",
      "",
      "  --verbose  also print the tokens deliberately not mapped, with their reason",
      "  --reverse  also warn about CI gates neither doc mentions",
      "",
      "Reads docs/PRODUCT.md and AGENTS.md, checks every named path exists, and checks every",
      "named gate is wired into .github/workflows/*.yml or scripts/check.sh."
    ].join("\n")
  );
}

export function main(argv = process.argv.slice(2)) {
  let options;
  try {
    options = parseArguments(argv);
  } catch (error) {
    console.error(`doc-gate-map: ${error.message}`);
    return 2;
  }
  if (options.help) {
    usage();
    return 0;
  }
  const sources = readSources();
  const wiring = wiringText();
  const { rows, skipped, warnings, staleKnown } = buildMap({ sources, wiring });
  console.log(formatMap(rows));
  const gates = rows.filter((row) => row.gate);
  const missing = rows.filter((row) => row.exists === false);
  const unwired = gates.filter((row) => !row.wired && !row.knownUnwired);
  const known = gates.filter((row) => row.knownUnwired);
  console.log("");
  console.log(
    `doc-gate-map: ${rows.length} references (${rows.filter((row) => row.doc === DOC_FILES[0]).length} in ${DOC_FILES[0]}, ${rows.filter((row) => row.doc === DOC_FILES[1]).length} in ${DOC_FILES[1]})`
  );
  console.log(
    `doc-gate-map: ${gates.length} gates named, ${gates.filter((row) => row.wired).length} wired, ${gates.filter((row) => row.knownUnwired).length} known gap(s)`
  );
  console.log(`doc-gate-map: ${missing.length} missing path(s), ${unwired.length} unwired gate(s), ${known.length} known gap(s)`);
  if (missing.length) {
    console.log("");
    console.log("MISSING (the doc names a path that is not there):");
    for (const row of missing) console.log(`  ${row.location}  ${row.span}  -> ${row.existsDetail.join("; ")}`);
  }
  if (unwired.length) {
    console.log("");
    console.log("UNWIRED (the doc presents a gate that CI and check.sh never run):");
    for (const row of unwired) console.log(`  ${row.location}  ${row.span}`);
  }
  if (known.length) {
    console.log("");
    console.log("KNOWN GAPS (allowed, with the reason recorded in the script):");
    for (const row of known) console.log(`  ${row.location}  ${row.span}  (${row.knownUnwired})`);
  }
  if (staleKnown.length) {
    console.log("");
    console.log("STALE KNOWN GAP (no unwired gate matches it any more; remove the entry):");
    for (const entry of staleKnown) console.log(`  ${entry.match}`);
  }
  if (warnings.length) {
    console.log("");
    console.log("WARNINGS:");
    for (const warning of warnings) console.log(`  ${warning}`);
  }
  if (options.reverse) {
    const reverse = reverseGaps(sources, wiring);
    console.log("");
    console.log(`REVERSE (${reverse.length} CI script(s) neither doc mentions; informational):`);
    for (const script of reverse) console.log(`  ${script}`);
  }
  if (options.verbose) {
    console.log("");
    console.log(`SKIPPED (${skipped.length} span(s) deliberately not mapped):`);
    for (const item of skipped) console.log(`  ${item.location}  ${item.span}  (${item.reason})`);
  }
  return missing.length || unwired.length || warnings.length ? 1 : 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exit(main());
}
