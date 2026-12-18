#!/usr/bin/env node
// THE HOSTLESS COPY BAN-LIST GATE.
//
// The approved architecture for the group is hostless: every member holds the same signed group
// state, admins approve changes together, the page calls a target directly (`POST /api/group/mcp`,
// page caller grant only), and AI clients call `/mcp/all` with a fleet token whose explicit machine
// list the target verifies itself. There is no group host, no host address / `host_peer_id`, no
// host aggregate or host-minted per-call grant, no host-private listener, no `/mcp/:device`, no
// `device`-kind group token, no "all group machines" token scope and no `MCP (all machines)` door.
//
// This gate scans the current operator-facing copy — the product statement, README, quickstart and
// client/architecture docs, and the public landing page, Chinese dictionary and social card source
// — for those retired host-shaped phrases, so old copy cannot creep back after the rewrite. The
// page's rendered strings are asserted by the page jsdom suite; pass `--include-page` to also scan
// the local-page source (`device/console-page/web/src/local/**`, `localApi.ts`, `localRoutes.ts`,
// `localDoor.ts`) and `device/desktop-electron/src/tray-menu.js` once the page lanes have landed.
//
//   node scripts/check-hostless-copy.mjs [--root <dir>] [--include-page] [--verbose]
//
// What is NOT a violation (and is tested):
//   - the `host` tool family and `host.facts` / `host.restart` tool names;
//   - "Electron host", the desktop shell's architecture, and "host window" / `host.html`;
//   - hostname / host:port networking, the `hosts` file and `monitor.add`'s `host` argument;
//   - "hosted console" / "hosted sandbox" in the "not a hosted console" disclaimers;
//   - explicitly historical 2.2.0 statements (a line that names 2.2.0, legacy, retired, rollback,
//     earlier or historical — e.g. "the 2.2.0 host role is retained only for rollback");
//   - explicit negations ("no machine is the host", "no host service is created");
//   - historical records, design docs and the living handoff/index/operations/release docs, which
//     are allowlisted by path below and may keep the 2.2.0 host record as written.
//
// The historical allowlist is explicit, each entry names why, and a stale entry fails the gate (so
// the allowlist cannot rot). The gate never edits or rewrites history: it only keeps retired
// host-shaped wording out of the copy an operator reads today.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));

/**
 * Current-copy surfaces scanned by default. `landing/public/assets/lang-zh.<hash>.js` is added by
 * `resolveScanFiles` because its content hash changes whenever the Chinese copy changes.
 */
export const SCAN_FILES = [
  "docs/PRODUCT.md",
  "README.md",
  "docs/QUICKSTART.md",
  "docs/CONNECT-MCP.md",
  "docs/ARCHITECTURE.md",
  "landing/public/index.html",
  "landing/og.html"
];

/** The Chinese dictionary is content-addressed; find the one file that defines it. */
export const LANG_ZH_DIR = "landing/public/assets";
export const LANG_ZH_PATTERN = /^lang-zh(?:\.[0-9a-f]{10})?\.js$/;

/**
 * Page-lane source scanned only with `--include-page`. The retained legacy hub-entry page
 * (`src/App.tsx`, `ConnectSheet.tsx`, ...) and the old-mode tests are deliberately not in this list:
 * retiring that page is a separate follow-up, and the legacy files still carry host wording.
 * The list is the local page plus the tray slot; the page jsdom suite remains the rendered proof.
 */
export const PAGE_FILES = [
  "device/console-page/web/src/local/LocalApp.tsx",
  "device/console-page/web/src/local/LocalFleet.tsx",
  "device/console-page/web/src/local/LocalGroup.tsx",
  "device/console-page/web/src/local/localGroupModel.ts",
  "device/console-page/web/src/local/LocalProposals.tsx",
  "device/console-page/web/src/local/LocalInvites.tsx",
  "device/console-page/web/src/local/LocalRecovery.tsx",
  "device/console-page/web/src/localApi.ts",
  "device/console-page/web/src/localRoutes.ts",
  "device/console-page/web/src/localDoor.ts",
  "device/desktop-electron/src/tray-menu.js"
];

/**
 * Paths that are records or reference material, explicitly allowlisted from the ban list. Each
 * entry is a workspace-relative path prefix (or glob-style `/**` prefix) and the reason it is
 * exempt. Historical design/acceptance/release/operations records keep the 2.2.0 host truth as
 * written; the living index and landing README describe the dated 2.2.0 state and the prior
 * preview; `docs/design/**` is the approved design and its superseded predecessor.
 */
export const HISTORICAL_ALLOWLIST = [
  {
    path: "docs/design/",
    reason: "approved hostless design, the superseded 2026-12-17 design/acceptance, and the living status handoff; dated records keep the 2.2.0 host truth"
  },
  {
    path: "docs/RELEASE.md",
    reason: "release record; the 2.2.0 canary and step-by-step host history stay as written until the Lead records the hostless candidate"
  },
  {
    path: "docs/OPERATIONS.md",
    reason: "operator runbook/2.2.0 canary history; slice 5 owns the hostless migration runbook"
  },
  {
    path: "docs/README.md",
    reason: "document index; describes the superseded design/records by name"
  },
  {
    path: "landing/README.md",
    reason: "maintainer notes; dated 2.2.0 deploy/canary history and the prior-preview record"
  }
];

/**
 * Allowed-context helpers. A rule may name an `unless` regex: when it matches the same line, the
 * match is explicitly historical or negated and is not a violation. The terms are deliberately
 * narrow: a line must name 2.2.0/legacy/retired/rollback/earlier/historical/old, or negate the
 * host ("no host", "no machine is the host", "not a host").
 */
const HISTORICAL_CONTEXT = /\b(?:2\.2\.0|legacy|retired|rollback|earlier|historical|old)\b/i;
const NEGATED_HOST_CONTEXT =
  /\bno (?:(?:fixed|special|group|central|permanent|dedicated) )?host\b|\bno machine is the host\b|\bnot (?:a|the) host\b|\bnever (?:a|the) host\b/i;
const HISTORICAL_OR_NEGATED = new RegExp(
  `(?:${HISTORICAL_CONTEXT.source})|(?:${NEGATED_HOST_CONTEXT.source})`,
  "i"
);

/**
 * The ban list. Every pattern is matched per line and case-insensitively. A match is a violation
 * unless the rule's `unless` regex also matches that line. `title` is printed with the failure.
 *
 * Deliberately narrow, so technical `host` wording stays legal: these rules never ban bare `host`
 * or `the host` on its own — only the retired authority phrases, named host surfaces and the
 * host-shaped state/UI labels.
 */
export const BAN_RULES = [
  {
    id: "host-peer-id",
    title: "retired host_peer_id / hub_peer_id as the group address",
    patterns: [
      /\bhost[ _-]?peer[ _-]?id\b/i,
      /\bhub[ _-]?peer[ _-]?id\b/i,
      /\b64-hex host\b/i,
      /\bhost's 64\b/i
    ]
  },
  {
    id: "group-host",
    title: "group host as authority (the group has no host; state is shared by members)",
    patterns: [/\bgroup[- ]host(?:ed|s)?\b/i, /\bhost of the group\b/i]
  },
  {
    id: "host-authority",
    title: "the retired host authority / host-operated surface",
    patterns: [
      /\bthe host's\b/i,
      /\bthe host(?:'s)?\s+(?:is|was|runs|owns|holds|listens|answers|reports|stores|mints|authoris|authoriz|verifies|validates|resolves|forwards|routes|controls|manages|keeps|has|can|will|would|does|did|role|service|listener|process|aggregate|router|relay|proxy|address)\b/i,
      /\b(?:via|through|to|from|at|on) the host\b/i,
      /\bhost[- ](?:minted|aggregate|router|owned|private)\b/i,
      /\bhost (?:address|role|service|listener|process|aggregate|router|relay|proxy|store|registry|custody|authority|token|tokens|audit|presence|machine|box|node)\b/i
    ],
    unless: HISTORICAL_OR_NEGATED
  },
  {
    id: "host-address",
    title: "host/group address (a join uses an invite link, not an address)",
    patterns: [/\b(?:group|host) address\b/i, /\bgroup's (?:64-hex )?address\b/i, /\b64-hex group address\b/i]
  },
  {
    id: "host-unreachable",
    title: "retired host-down/host-unreachable state (out of sync / peer unreachable instead)",
    patterns: [
      /\bhost[ _-]?unreachable\b/i,
      /\bhost unreachable\b/i,
      /\bgroup unreachable\b/i,
      /\bhost[ _-]?down\b/i,
      /\bgroup_host_required\b/i,
      /\balready_host\b/i
    ]
  },
  {
    id: "all-machines-scope",
    title: "retired all-machines token scope / door label (explicit machine list; group MCP names the token's machines)",
    patterns: [
      /\ball group machines\b/i,
      /\bMCP\s*[·(]\s*all machines\b/i,
      /\b(?:any|every) machine in (?:the|your) group\b/i,
      /\ball machines in (?:the|your) group\b/i,
      /\bgroup's all-machines\b/i
    ]
  },
  {
    id: "all-machines-wildcard",
    title: "all-machines wildcard scope (device scope is an explicit non-empty list)",
    patterns: [/\ball[- ]machines? (?:scopes?|wildcards?)\b/i],
    unless: HISTORICAL_OR_NEGATED
  },
  {
    id: "device-token",
    title: "retired device-kind token wording (local /mcp uses the install token; group /mcp/all uses a fleet token)",
    patterns: [/\bdevice`?[- ]kind (?:group )?tokens?\b/i, /\bdevice`?[- ]tokens?\b/i],
    unless: HISTORICAL_OR_NEGATED
  },
  {
    id: "host-private-mcp-route",
    title: "retired host-private /mcp/:device door",
    patterns: [/\bmcp\/(?::device|<device)/i]
  },
  {
    id: "self-hosted-group",
    title: "self-hosted-group framing (a private group of your own machines)",
    patterns: [/\bself[- ]hosted (?:group|hub|fleet)\b/i],
    unless: HISTORICAL_OR_NEGATED
  },
  {
    id: "you-host-the-group",
    title: "retired 'a private group you host' framing (a private group of your own machines)",
    patterns: [
      /\bgroup you host\b/i,
      /\bhost yourself\b/i,
      /\bhost (?:the|a|your) group\b/i
    ],
    unless: HISTORICAL_OR_NEGATED
  },
  {
    id: "admin-pairing",
    title: "retired Admin pairing label (promote a member to admin; a pairing code is only delivery/correlation)",
    patterns: [/\badmin pairing\b/i],
    unless: HISTORICAL_OR_NEGATED
  },
  // The Chinese dictionary carries the same story key-for-key. These catch the old host-framed
  // landing strings (host, self-hosted, all machines, admin pairing, device token).
  {
    id: "zh-host-authority",
    title: "Chinese host/host-address wording (the group has no host)",
    patterns: [/主机/]
  },
  {
    id: "zh-self-hosted",
    title: "Chinese self-hosted group framing (a private group of your own machines)",
    patterns: [/自托管/]
  },
  {
    id: "zh-all-machines",
    title: "Chinese all-machines scope/door wording",
    patterns: [/全部机器/, /任意机器/, /所有机器/, /组内任意/]
  },
  {
    id: "zh-device-token",
    title: "Chinese device-token wording (install token / fleet token)",
    patterns: [/设备令牌/]
  },
  {
    id: "zh-admin-pairing",
    title: "Chinese admin-pairing wording (promote a member to admin)",
    patterns: [/管理员配对/]
  }
];

/** True when `relPath` matches an explicit historical allowlist entry (workspace-relative POSIX). */
export function isAllowlistedHistorical(relPath, allowlist = HISTORICAL_ALLOWLIST) {
  const normalized = relPath.split(sep).join("/");
  return allowlist.some((entry) =>
    entry.path.endsWith("/") ? normalized.startsWith(entry.path) : normalized === entry.path
  );
}

/** Resolve which files the gate scans under `root` (plus `includePage`). */
export function resolveScanFiles(root = repoRoot, { includePage = false } = {}) {
  const files = [];
  const missing = [];
  for (const rel of SCAN_FILES) {
    if (existsSync(join(root, rel))) files.push(rel);
    else missing.push(rel);
  }
  const assetsDir = join(root, LANG_ZH_DIR);
  const langFiles = existsSync(assetsDir) ? readdirSync(assetsDir).filter((name) => LANG_ZH_PATTERN.test(name)) : [];
  if (langFiles.length === 1) files.push(`${LANG_ZH_DIR}/${langFiles[0]}`);
  else if (langFiles.length === 0) missing.push(`${LANG_ZH_DIR}/lang-zh.<hash>.js`);
  else missing.push(`${LANG_ZH_DIR}/lang-zh.<hash>.js (found ${langFiles.length}: ${langFiles.join(", ")})`);

  if (includePage) {
    for (const rel of PAGE_FILES) {
      if (existsSync(join(root, rel)) && statSync(join(root, rel)).isFile()) files.push(rel);
    }
  }
  return { files, missing };
}

/** Scan one text line against the ban rules; returns the violations found on that line. */
export function checkLine(line, ruleSet = BAN_RULES) {
  const violations = [];
  for (const rule of ruleSet) {
    if (rule.unless && rule.unless.test(line)) continue;
    for (const pattern of rule.patterns) {
      pattern.lastIndex = 0;
      if (pattern.test(line)) {
        violations.push({ rule: rule.id, title: rule.title });
        break;
      }
    }
  }
  return violations;
}

/** Scan one text; exported so the tests can exercise rules without building a whole fixture. */
export function checkText(text, { file = "<text>", ruleSet = BAN_RULES } = {}) {
  const failures = [];
  const lines = text.split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    for (const hit of checkLine(lines[index], ruleSet)) {
      failures.push({
        file,
        line: index + 1,
        rule: hit.rule,
        title: hit.title,
        excerpt: lines[index].trim().slice(0, 220)
      });
    }
  }
  return failures;
}

/**
 * Run the gate on the repository (or a `--root` fixture). Returns the failures plus what was
 * scanned; the CLI turns a non-empty failure list into exit 1.
 */
export function checkHostlessCopy({
  root = repoRoot,
  includePage = false,
  strictAllowlist = root === repoRoot,
  allowlist = HISTORICAL_ALLOWLIST
} = {}) {
  const { files, missing } = resolveScanFiles(root, { includePage });
  const failures = [];
  for (const rel of missing) {
    failures.push({
      file: rel,
      line: 0,
      rule: "missing-copy-surface",
      title: "current-copy surface is missing",
      excerpt: ""
    });
  }

  for (const rel of files) {
    if (isAllowlistedHistorical(rel, allowlist)) continue;
    const text = readFileSync(join(root, rel), "utf8");
    for (const failure of checkText(text, { file: rel })) {
      failures.push(failure);
    }
  }

  // Explicit allowlist hygiene: on the real tree, an allowlist entry that names a path that does
  // not exist is stale and fails, so the allowlist cannot quietly cover nothing.
  const staleAllowlist = [];
  for (const entry of allowlist) {
    const path = entry.path.endsWith("/") ? entry.path.slice(0, -1) : entry.path;
    if (!existsSync(join(root, path))) staleAllowlist.push(entry.path);
  }
  if (strictAllowlist) {
    for (const path of staleAllowlist) {
      failures.push({
        file: path,
        line: 0,
        rule: "stale-allowlist",
        title: "historical allowlist entry names a path that does not exist",
        excerpt: ""
      });
    }
  }

  return {
    root,
    filesScanned: files,
    failures,
    staleAllowlist,
    strictAllowlist
  };
}

function parseArgs(argv) {
  const options = { root: repoRoot, includePage: false, verbose: false, help: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--root") {
      const value = argv[i + 1];
      if (!value) throw new Error("--root needs a directory");
      options.root = resolve(value);
      i += 1;
    } else if (arg === "--include-page") {
      options.includePage = true;
    } else if (arg === "--verbose") {
      options.verbose = true;
    } else if (arg === "-h" || arg === "--help") {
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
    console.error(`hostless-copy: ${error.message}`);
    process.exit(2);
  }
  if (options.help) {
    console.log("usage: node scripts/check-hostless-copy.mjs [--root <dir>] [--include-page] [--verbose]");
    return;
  }

  const result = checkHostlessCopy({
    root: options.root,
    includePage: options.includePage,
    strictAllowlist: options.root === repoRoot
  });

  if (options.verbose) {
    console.log(`hostless-copy: scanning ${result.filesScanned.length} file(s) under ${options.root}`);
    for (const file of result.filesScanned) console.log(`  scan ${file}`);
    console.log("hostless-copy: historical allowlist (exempt from the ban list):");
    for (const entry of HISTORICAL_ALLOWLIST) console.log(`  exempt ${entry.path} — ${entry.reason}`);
  }

  if (result.failures.length) {
    console.error(`hostless-copy: ${result.failures.length} problem(s)`);
    for (const failure of result.failures) {
      const where = failure.line > 0 ? `${failure.file}:${failure.line}` : failure.file;
      console.error(`  FAIL ${where} [${failure.rule}] ${failure.title}`);
      if (failure.excerpt) console.error(`       ${failure.excerpt}`);
    }
    process.exit(1);
  }

  console.log(
    `hostless-copy: ok — ${result.filesScanned.length} current-copy files scanned, ${BAN_RULES.length} ban rules, 0 violations (${HISTORICAL_ALLOWLIST.length} historical paths allowlisted)`
  );
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
