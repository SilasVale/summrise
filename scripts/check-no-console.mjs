#!/usr/bin/env node
// THE STATIC NO-CONSOLE GATE.
//
// The local page is served only on this machine's loopback origin: there is no public console, no
// operator login route, no operator token input and no operator session cookie. This gate scans the
// active runtime, page, desktop, landing and CI surfaces for those retired signals, so a new
// reference fails here in about a second instead of in a live gate or a release.
//
//   node scripts/check-no-console.mjs [--root <dir>] [--verbose]
//
// What it proves:
//   1. no `console.saisi.online` public console origin in runtime, page, desktop, landing, CI or
//      packaged-unit sources (test fixtures, docs and the release-mirror/tooling trees are exempt);
//   2. no retired `summrise-console` crate/binary/service/path, no `device/console/**` files and no
//      `console` workspace member (the `summrise-console-page` and `summrise-console-logic` crates
//      are the embedded page/wasm and are not the retired service);
//   3. no operator login routes (`/auth`, `/next`, `/logout`, `/entry/identity`,
//      `/principal/assertion`) in active sources;
//   4. no operator-token / operator-session-cookie / login-link / entry-session store in active
//      sources;
//   5. no old operator sign-in UI in the page, desktop shell or shipped landing page.
//
// Legacy names that are deliberately NOT violations (plan D6/D8):
//   - `console.json` (retired hub-origin pointer, but the name is still a legacy file name),
//   - `console-token.json` (retained channel-credential name),
//   - `SUMMRISE_CONSOLE_GRANT_KEY` (retained compile-time root pin name),
//   - `console-page` / `console-logic` crate and directory names.
//
// The allowlist below is deliberately small and each entry is scoped to the exact files that
// need it and names why. It covers:
//   - inline unit tests and config doc examples that assert a retired thing is absent;
//   - the retained legacy hub-entry operator auth/routes/session/UI code (and the committed
//     bundle that still includes that page) deprecated in v2.2.16 and tracked for removal in
//     the 2026-12-28 legacy-retirement record (git history); the local entry returns LocalApp before it,
//     and the hub page stays only for the hub origin and old-mode tests;
//   - the desktop document allowlist comments that name retired paths only to refuse them;
//   - legacy auth-realm/store-log-prefix uses of the string `summrise-console`;
//   - the release-mirror origin in `installer.yml` (distribution tooling, owned by the release
//     lane; the runtime never reads it).
// An exemption counts only when one of the rule's patterns actually matches in the allowlisted
// file, and a stale entry (one that matches nothing in the repository root) fails the gate so
// the allowlist cannot rot; a `--root` fixture is not held to the repository's own exemptions.
// `docs/**`, `scripts/**`, `deploy/**`, `device/release/**`, `.superpowers/**`, release notes and
// other historical/test-fixture trees are outside the scan. Run with `--verbose` to see the
// allowlist and how many matches each exemption covered.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));

/** Files and directories that are never active product code. */
const IGNORED_DIRS = new Set(["node_modules", "target", ".git", ".superpowers", "__pycache__"]);
const BINARY_EXTENSIONS = new Set([
  ".png", ".ico", ".webp", ".jpg", ".jpeg", ".gif", ".wasm", ".woff", ".woff2", ".ttf", ".eot",
  ".pdf", ".zip", ".exe", ".dll", ".so", ".dylib", ".bin", ".rlib", ".rmeta", ".map",
]);

/**
 * Test and fixture paths. Their whole job is to assert a retired thing is absent or to stand in
 * for a legacy state, so they are exempt from every rule.
 */
const TEST_PATH_PATTERNS = [
  /(?:^|\/)test\//,
  /(?:^|\/)tests\//,
  /(?:^|\/)fixtures?\//,
  /(?:^|\/)__tests__\//,
  /\.(?:test|spec)\.[cm]?[jt]sx?$/,
  /_test\.[cm]?[jt]sx?$/,
  /(?:^|\/)tests\.rs$/,
  /_test\.rs$/,
  /(?:^|\/)test_support\.rs$/,
];

/** Surfaces the gate reads. `rules` limits which rules apply to a surface. */
const SURFACES = [
  { id: "runtime", type: "dir", path: "device/device/src" },
  { id: "control", type: "dir", path: "device/control/src" },
  { id: "launch", type: "dir", path: "device/launch/src" },
  { id: "page-rust", type: "dir", path: "device/console-page/src" },
  { id: "page-web", type: "dir", path: "device/console-page/web/src" },
  { id: "page-dist", type: "dir", path: "device/console-page/web/dist" },
  { id: "desktop", type: "dir", path: "device/desktop-electron/src" },
  { id: "landing", type: "dir", path: "landing/public" },
  { id: "workflows", type: "dir", path: ".github/workflows" },
  { id: "packaging", type: "dir", path: "packaging" },
  { id: "cargo", type: "file", path: "device/Cargo.toml" },
];

/** The old operator sign-in UI only makes sense on UI surfaces; runtime/control comments do not. */
const UI_SURFACES = new Set(["page-rust", "page-web", "page-dist", "desktop", "landing"]);

/**
 * Legacy spellings of the retired console name that are NOT a service, binary or path and that
 * existing auth/store code still legitimately carries:
 *   - the MCP door's HTTP `Bearer realm="summrise-console"` challenge;
 *   - the control store's `summrise-console: ...` warning prefix.
 * They are masked (same length, so line numbers stay exact) before the retired-service pattern
 * runs, so a new `summrise-console` binary/service/crate reference still fails.
 */
const LEGACY_SERVICE_TEXT = [
  /Bearer realm=\\?"summrise-console\\?"/g,
  /summrise-console(?=:)/g,
];

function maskLegacyServiceText(text) {
  let masked = text;
  for (const pattern of LEGACY_SERVICE_TEXT) {
    masked = masked.replace(pattern, (match) =>
      match.replace(/summrise-console/g, "x".repeat("summrise-console".length)),
    );
  }
  return masked;
}

/**
 * A rule has one or more RegExp patterns (all matched with the `g` flag). A match is a violation
 * unless the file path is allowlisted for that rule.
 */
export const RULES = [
  {
    id: "public-console-origin",
    title: "public console origin",
    patterns: [/console\.saisi\.online/gi],
  },
  {
    id: "retired-console-service",
    title: "retired console service",
    // `summrise-console-page` / `summrise-console-logic` and `summrise-console-*.exe` artifacts are
    // not matched: the lookahead requires the name to end here (or before a non-name character).
    patterns: [/summrise-console(?![A-Za-z0-9_-])/g],
  },
  {
    id: "operator-login-route",
    title: "operator login route",
    // Quoted/bare route paths: `"/auth"`, `'/next'`, `POST /auth`, `` `/entry/identity` ``, a
    // `/principal/assertion` path. `/api/authorize`, `next_cursor` and similar stay clean.
    patterns: [
      new RegExp(
        "(?:[\"'`]|\\s|^)/(?:auth|next|logout|entry/identity|principal/assertion)(?=[?\"'`\\s),.;:]|$)",
        "gm",
      ),
    ],
  },
  {
    id: "operator-auth",
    title: "operator token, cookie or login link",
    patterns: [
      /summrise_entry(?:_refresh)?/g,
      /entry-sessions\.json/g,
      /operator\.token/g,
      /operator_token_(?:file|path)/g,
      /--login-link\b|(?<![\w-])login-link\b/g,
      /login\.code\b/g,
    ],
  },
  {
    id: "operator-login-ui",
    title: "old operator sign-in UI",
    patterns: [
      /Sign in to the console/g,
      /You are signed in/g,
      /Summrise console/g,
      /#signin\b/g,
      /signInPanel/g,
      /signed in at the hub entry/g,
      /hubAccessUrl/g,
      // "no operator token" is shipped copy explaining what is absent; "Operator token" is the old
      // label. The negative lookbehind keeps the negation clean.
      /(?<!no )operator token/gi,
    ],
  },
];

const ALLOWLIST = [
  // ---- public console origin: inline gate/origin unit tests and legacy hub-entry config ----
  {
    rule: "public-console-origin",
    match: /^device\/device\/src\/http\/gate\.rs$/,
    reason: "inline unit tests prove a public Host/Origin is refused; no runtime default or URL",
  },
  {
    rule: "public-console-origin",
    match: /^device\/device\/src\/config\/role_file\.rs$/,
    reason: "legacy hub-entry role.json doc example and its unit test; not a runtime constant",
  },
  {
    rule: "public-console-origin",
    match: /^device\/device\/src\/entry\/origin\.rs$/,
    reason: "inline unit tests for the legacy entry allowed-hosts origin policy",
  },
  {
    rule: "public-console-origin",
    match: /^\.github\/workflows\/installer\.yml$/,
    reason: "release-mirror distribution URL (task-95/plan A2.7); the runtime never reads it",
  },
  {
    rule: "retired-console-service",
    match: /^\.github\/workflows\/installer\.yml$/,
    reason: "historical retirement comment (`summrise-console.exe` retired); release tooling",
  },

  // ---- legacy hub-entry operator auth/routes: deprecated 2026-12-28, tracked in the 2026-12-28 legacy-retirement record (git history) ----
  {
    rule: "operator-login-route",
    match:
      /^device\/device\/src\/entry\/(?:auth|door|identity|sessions)\.rs$|^device\/device\/src\/entry\/routes\/matrix\.rs$/,
    reason: "legacy hub-entry operator routes (`/auth`, `/next`, `/entry/identity`); deprecated 2026-12-28, retirement tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-login-route",
    match: /^device\/device\/src\/hub\.rs$/,
    reason: "legacy hub-entry `POST /auth` login comment/test; deprecated 2026-12-28, retirement tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-login-route",
    match: /^device\/console-page\/src\/(?:static_page\.rs|lib\.rs)$/,
    reason: "legacy `/` ?code= redirect to the retired entry `/next`; deprecated 2026-12-28, retirement tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-login-route",
    match:
      /^device\/control\/src\/(?:mint\/.*|serve\/(?:handlers\/mint|health|routes)\.rs)$/,
    reason: "legacy hub-entry page-assertion mint route/table (`/principal/assertion`); retired with that page",
  },
  {
    rule: "operator-login-route",
    match: /^device\/console-page\/web\/src\/entryIdentity\.ts$/,
    reason: "legacy hub-entry `/entry/identity` document comments; retained for hub mode, deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-login-route",
    match:
      /^device\/console-page\/web\/src\/(?:App\.tsx|api\.ts|main\.tsx)$/,
    reason:
      "retained legacy hub-entry sign-in calls/comments (`/auth`, `/logout`, `/principal/assertion`, `/entry/identity`); the local entry returns LocalApp first; deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-login-route",
    match: /^device\/console-page\/web\/dist\/index\.html$/,
    reason: "committed bundle includes the retained legacy hub-entry page; deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history) (`build-web.sh --check` keeps it fresh)",
  },
  {
    rule: "operator-login-route",
    match: /^device\/desktop-electron\/src\/hub-entry\.js$/,
    reason: "document allowlist names retired paths only to refuse them; tests pin the refusal",
  },
  {
    rule: "operator-auth",
    match: /^device\/device\/src\/entry\/(?:auth|sessions)\.rs$/,
    reason: "legacy hub-entry operator cookie/session store; deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-auth",
    match:
      /^device\/device\/src\/(?:hub\.rs|hub\/.*|ceremony\.rs|main\.rs|config\/role_file\.rs|config\/parse\.rs)$/,
    reason: "legacy hub boot / operator token path / login-link one-shot; deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-auth",
    match: /^device\/control\/src\/(?:identity\/.*|config\.rs)$/,
    reason: "legacy control operator-token / login-code custody; deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-auth",
    match: /^device\/console-page\/src\/static_page\.rs$/,
    reason: "legacy login-link comment on the page router; removed with the entry `/next`",
  },

  // ---- retained legacy hub-entry operator UI: hub origin only; deprecated 2026-12-28 ----
  {
    rule: "operator-login-ui",
    match:
      /^device\/console-page\/web\/src\/(?:App\.tsx|AccountMenu\.tsx|navigation\.ts|main\.tsx)$/,
    reason:
      "retained legacy hub-entry sign-in UI (`#signin`, `Sign in to the console`, account menu); the local entry returns LocalApp first; deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
  {
    rule: "operator-login-ui",
    match: /^device\/console-page\/web\/dist\/index\.html$/,
    reason: "committed bundle includes the retained legacy hub-entry page; deprecated 2026-12-28 and tracked in the 2026-12-28 legacy-retirement record (git history)",
  },
];

function toPosix(path) {
  return path.split(sep).join("/");
}

function isTestPath(rel) {
  return TEST_PATH_PATTERNS.some((pattern) => pattern.test(rel));
}

function isIgnoredFile(rel) {
  const lower = rel.toLowerCase();
  for (const ext of BINARY_EXTENSIONS) if (lower.endsWith(ext)) return true;
  return false;
}

function walkFiles(root, relDir) {
  const base = join(root, relDir);
  if (!existsSync(base)) return [];
  let info;
  try {
    info = statSync(base);
  } catch {
    return [];
  }
  if (info.isFile()) return [relDir];
  const files = [];
  const stack = [relDir];
  while (stack.length > 0) {
    const current = stack.pop();
    let entries;
    try {
      entries = readdirSync(join(root, current), { withFileTypes: true });
    } catch {
      continue;
    }
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      if (entry.isDirectory()) {
        if (IGNORED_DIRS.has(entry.name)) continue;
        stack.push(join(current, entry.name));
      } else if (entry.isFile()) {
        files.push(toPosix(join(current, entry.name)));
      }
    }
  }
  return files.sort();
}

function lineOf(text, index) {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i += 1) {
    if (text.charCodeAt(i) === 10) line += 1;
  }
  return line;
}

function excerpt(text, index, length) {
  let start = Math.max(0, index - 60);
  let end = Math.min(text.length, index + length + 60);
  while (start > 0 && text[start - 1] !== "\n") start -= 1;
  while (end < text.length && text[end] !== "\n") end += 1;
  const line = text.slice(start, end).replace(/\s+/g, " ").trim();
  return line.length > 200 ? `${line.slice(0, 197)}...` : line;
}

function allowlistHits(rel, ruleId) {
  return ALLOWLIST.filter((entry) => entry.rule === ruleId && entry.match.test(rel));
}

function checkRetiredConsoleCrate(root) {
  const violations = [];
  const consoleDir = join(root, "device/console");
  if (existsSync(consoleDir)) {
    let files = [];
    try {
      files = walkFiles(root, "device/console");
    } catch {
      files = [];
    }
    for (const rel of files) {
      if (isTestPath(rel)) continue;
      violations.push({
        rule: "retired-console-path",
        path: rel,
        line: 1,
        excerpt: rel,
        message: "file under device/console: the summrise-console crate is retired",
      });
    }
  }

  const cargoRel = "device/Cargo.toml";
  const cargoPath = join(root, cargoRel);
  if (existsSync(cargoPath)) {
    const text = readFileSync(cargoPath, "utf8");
    const membersMatch = text.match(/members\s*=\s*\[([\s\S]*?)\]/);
    if (membersMatch) {
      const members = [...membersMatch[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
      for (const member of members) {
        if (member === "console" || member === "summrise-console" || /(?:^|\/)console$/.test(member)) {
          violations.push({
            rule: "retired-console-workspace",
            path: cargoRel,
            line: lineOf(text, membersMatch.index ?? 0),
            excerpt: `members includes "${member}"`,
            message: "the retired summrise-console crate cannot return to the workspace",
          });
        }
      }
    }
  }
  return violations;
}

/**
 * Scan the active surfaces under `root` for retired console/login signals.
 *
 * @param {{root?: string}} [options]
 * @returns {{root: string, filesScanned: number, rules: number, violations: Array<object>, allowlisted: Array<object>, unusedAllowlist: Array<object>, strictAllowlist: boolean}}
 */
export function checkNoConsole({ root = repoRoot } = {}) {
  const resolvedRoot = resolve(root);
  const violations = [];
  const files = [];

  for (const surface of SURFACES) {
    for (const rel of walkFiles(resolvedRoot, surface.path)) {
      if (isIgnoredFile(rel)) continue;
      files.push({ rel, surface });
    }
  }

  const cache = new Map();
  function read(rel) {
    if (!cache.has(rel)) {
      const buffer = readFileSync(join(resolvedRoot, rel));
      // A NUL byte means binary even when the extension is not in the skip list.
      const text = buffer.includes(0) ? null : buffer.toString("utf8");
      cache.set(rel, text);
    }
    return cache.get(rel);
  }

  let filesScanned = 0;
  const usage = new Map(ALLOWLIST.map((entry) => [entry, { hits: 0, files: new Set() }]));
  for (const { rel, surface } of files) {
    const text = read(rel);
    if (text === null) continue;
    filesScanned += 1;
    if (isTestPath(rel)) continue;

    for (const rule of RULES) {
      if (rule.id === "operator-login-ui" && !UI_SURFACES.has(surface.id)) continue;
      const hits = allowlistHits(rel, rule.id);
      for (const pattern of rule.patterns) {
        pattern.lastIndex = 0;
        const scannable =
          rule.id === "retired-console-service" ? maskLegacyServiceText(text) : text;
        let match;
        while ((match = pattern.exec(scannable)) !== null) {
          if (hits.length > 0) {
            for (const hit of hits) {
              const used = usage.get(hit);
              used.hits += 1;
              used.files.add(rel);
            }
          } else {
            violations.push({
              rule: rule.id,
              path: rel,
              line: lineOf(text, match.index),
              excerpt: excerpt(text, match.index, match[0].length),
              message: `${rule.title}: ${JSON.stringify(match[0])}`,
            });
          }
          if (match[0].length === 0) pattern.lastIndex += 1;
        }
      }
    }
  }

  violations.push(...checkRetiredConsoleCrate(resolvedRoot));
  violations.sort((a, b) =>
    a.path < b.path
      ? -1
      : a.path > b.path
        ? 1
        : a.line - b.line || (a.rule < b.rule ? -1 : a.rule > b.rule ? 1 : 0),
  );

  const allowlisted = ALLOWLIST.filter((entry) => usage.get(entry).hits > 0).map((entry) => {
    const used = usage.get(entry);
    return { rule: entry.rule, reason: entry.reason, hits: used.hits, files: used.files.size };
  });
  const unusedAllowlist = ALLOWLIST.filter((entry) => usage.get(entry).hits === 0).map((entry) => ({
    rule: entry.rule,
    reason: entry.reason,
    match: String(entry.match),
  }));

  return {
    root: resolvedRoot,
    filesScanned,
    rules: RULES.length,
    violations,
    allowlisted,
    unusedAllowlist,
    strictAllowlist: resolvedRoot === resolve(repoRoot),
  };
}

function parseArgs(argv) {
  const options = { root: repoRoot, verbose: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--root") {
      const value = argv[i + 1];
      if (!value) throw new Error("--root needs a directory");
      options.root = resolve(value);
      i += 1;
    } else if (arg === "--verbose" || arg === "-v") {
      options.verbose = true;
    } else if (arg === "--help" || arg === "-h") {
      options.help = true;
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  return options;
}

function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`no-console: ${error.message}`);
    process.exit(2);
  }
  if (options.help) {
    console.log("usage: node scripts/check-no-console.mjs [--root <dir>] [--verbose]");
    return;
  }

  const result = checkNoConsole({ root: options.root });
  if (options.verbose) {
    console.log("allowlist exemptions used:");
    if (result.allowlisted.length === 0) console.log("  (none)");
    for (const entry of result.allowlisted) {
      console.log(`  ${entry.rule} — ${entry.hits} match(es) in ${entry.files} file(s): ${entry.reason}`);
    }
    if (!result.strictAllowlist) {
      console.log(
        `allowlist entries not matched under this --root: ${result.unusedAllowlist.length} (only the repository root fails on stale entries)`,
      );
    }
  }
  if (result.violations.length > 0) {
    console.error(`no-console: ${result.violations.length} violation(s) in ${result.filesScanned} files scanned`);
    for (const violation of result.violations) {
      console.error(
        `  FAIL ${violation.rule} ${violation.path}:${violation.line} — ${violation.message} [${violation.excerpt}]`,
      );
    }
    process.exit(1);
  }
  if (result.strictAllowlist && result.unusedAllowlist.length > 0) {
    console.error(
      `no-console: ${result.unusedAllowlist.length} stale allowlist exemption(s) matched nothing — remove them:`,
    );
    for (const entry of result.unusedAllowlist) {
      console.error(`  STALE ${entry.rule} ${entry.match} — ${entry.reason}`);
    }
    process.exit(1);
  }
  console.log(
    `no-console: ok — ${result.filesScanned} files scanned across ${SURFACES.length} surfaces, ` +
      `${result.rules} rules, 0 violations, ${result.allowlisted.length} allowlist exemption(s) used`,
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
