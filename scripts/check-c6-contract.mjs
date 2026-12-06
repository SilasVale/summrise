#!/usr/bin/env node
// Dependency-free parity gate for the C6 channel-gap contract fixture.
//
//   node scripts/check-c6-contract.mjs                    # canonical fixture, exit 0/1
//   node scripts/check-c6-contract.mjs --fixture <path>   # same rules on another fixture
//
// The rules below are the canonical shape from c6-contract-clarify.md §"Canonical shape"
// and c6-l4-proposal.md §2. No product code is imported; no literal is duplicated from
// the product source — every expected value comes from the fixture itself.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

export const DEFAULT_FIXTURE = fileURLToPath(
  new URL("../.superpowers/sdd/round36-release/c6-contract-fixture.json", import.meta.url)
);
const SCRIPT = "scripts/check-c6-contract.mjs";

const isObj = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const isInteger = (v) => typeof v === "number" && Number.isInteger(v);
const isU64 = (v) => isInteger(v) && v >= 0 && v <= Number.MAX_SAFE_INTEGER;
const sameSet = (v, expected) =>
  Array.isArray(v) &&
  v.length === expected.length &&
  [...v].sort().join(",") === [...expected].sort().join(",");
const show = (v) => JSON.stringify(v);

// Each rule is a named, independently mutation-testable check. `ctx.err(path, message)`
// emits a precise, stable message; CLI prints "<path>: <message>" for every failure.
export const RULES = [
  {
    name: "schema",
    check(ctx) {
      const want = "c6-contract-fixture/1";
      if (ctx.f.schema !== want) ctx.err("schema", `expected ${show(want)}, got ${show(ctx.f.schema)}`);
    }
  },
  {
    name: "wire-key",
    check(ctx) {
      if (ctx.f.wire?.key !== "channel_gap_ms")
        ctx.err("wire.key", `expected "channel_gap_ms" (top-level device wire key), got ${show(ctx.f.wire?.key)}`);
    }
  },
  {
    name: "outage-key-set",
    check(ctx) {
      const want = ["away_ms", "back_at_ms", "source"];
      if (!sameSet(ctx.f.wire?.last_outage_keys, want))
        ctx.err("wire.last_outage_keys", `expected exactly ${want.join(", ")}, got ${show(ctx.f.wire?.last_outage_keys)}`);
    }
  },
  {
    name: "source-enum-set",
    check(ctx) {
      const want = ["console", "device"];
      if (!sameSet(ctx.f.wire?.source_values, want))
        ctx.err("wire.source_values", `expected exactly ${want.join(", ")}, got ${show(ctx.f.wire?.source_values)}`);
    }
  },
  {
    name: "precedence",
    check(ctx) {
      const want = "console pair,device gap,journal";
      if ((ctx.f.wire?.precedence ?? []).join(",") !== want)
        ctx.err("wire.precedence", `expected [${want}] (console wins over device), got ${show(ctx.f.wire?.precedence)}`);
    }
  },
  {
    name: "constants",
    check(ctx) {
      const c = ctx.f.constants ?? {};
      if (!isInteger(c.minute_ms) || c.minute_ms <= 0)
        ctx.err("constants.minute_ms", `expected a positive integer, got ${show(c.minute_ms)}`);
      const derived = [
        ["day_ms", 1440 * c.minute_ms, "1440 * minute_ms"],
        ["recovery_floor_ms", 5 * c.minute_ms, "5 * minute_ms"],
        ["max_channel_gap_ms", 30 * c.day_ms, "30 * day_ms"],
        ["over_max_channel_gap_ms", c.max_channel_gap_ms + 1, "max_channel_gap_ms + 1"]
      ];
      for (const [key, want, from] of derived) {
        if (c[key] !== want)
          ctx.err(`constants.${key}`, `expected ${want} (${from}), got ${show(c[key])}`);
      }
    }
  },
  {
    name: "parity-gate",
    check(ctx) {
      const p = ctx.f.parity_gate ?? {};
      if (p.script_in_tree !== true)
        ctx.err("parity_gate.script_in_tree", `expected true (a real in-tree gate), got ${show(p.script_in_tree)}`);
      if (p.status !== "active")
        ctx.err("parity_gate.status", `expected "active", got ${show(p.status)}`);
      if (p.script !== SCRIPT)
        ctx.err("parity_gate.script", `expected ${show(SCRIPT)}, got ${show(p.script)}`);
    }
  },
  {
    name: "return-epoch",
    check(ctx) {
      if (!isU64(ctx.f.return_instant?.epoch_ms))
        ctx.err("return_instant.epoch_ms", `expected a u64 epoch-ms number (never an ISO string), got ${show(ctx.f.return_instant?.epoch_ms)}`);
    }
  },
  {
    name: "return-iso",
    check(ctx) {
      const r = ctx.f.return_instant ?? {};
      if (isU64(r.epoch_ms) && r.iso !== new Date(r.epoch_ms).toISOString())
        ctx.err("return_instant.iso", `expected ${show(new Date(r.epoch_ms).toISOString())} from epoch_ms, got ${show(r.iso)}`);
    }
  },
  {
    name: "return-title",
    check(ctx) {
      const t = ctx.f.return_instant?.web_title;
      if (typeof t !== "string" || !t.includes("exactMoment") || !t.includes("epoch_ms"))
        ctx.err("return_instant.web_title", `expected the exactMoment(epoch_ms) title contract, got ${show(t)}`);
    }
  },
  {
    name: "required-cases",
    check(ctx) {
      for (const name of ["both_sources", "restart_inside_gap"]) {
        if (!(name in (ctx.f.cases ?? {})))
          ctx.err(`cases.${name}`, `required case ${name} is missing (both-sources / restart contract)`);
      }
    }
  },
  {
    name: "boundary-cases",
    check(ctx) {
      const c = ctx.f.constants ?? {};
      const gaps = Object.values(ctx.f.cases ?? {}).map((x) => x?.channel_gap_ms);
      if (!gaps.includes(c.max_channel_gap_ms))
        ctx.err("cases", `no case pins the inclusive max_channel_gap_ms boundary (${c.max_channel_gap_ms})`);
      if (!gaps.includes(c.over_max_channel_gap_ms))
        ctx.err("cases", `no case pins the rejected over_max_channel_gap_ms boundary (${c.over_max_channel_gap_ms})`);
    }
  },
  // ---- per-case shape rules ----
  {
    name: "case-gap-top-level",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        if (!Object.hasOwn(c ?? {}, "channel_gap_ms"))
          ctx.err(`case ${name}.channel_gap_ms`, "must be a top-level integer on the case (a nested or absent gap is not a device case)");
        else if (!(c.channel_gap_ms === null || isInteger(c.channel_gap_ms)))
          ctx.err(`case ${name}.channel_gap_ms`, `must be an integer ms or null when rejected, got ${show(c.channel_gap_ms)}`);
      }
    }
  },
  {
    name: "case-accepts-flag",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        if (typeof c?.console_accepts !== "boolean")
          ctx.err(`case ${name}.console_accepts`, `expected a boolean, got ${show(c?.console_accepts)}`);
      }
    }
  },
  {
    name: "case-gap-acceptance",
    check(ctx) {
      const max = ctx.f.constants?.max_channel_gap_ms;
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        const gap = c?.channel_gap_ms;
        const valid = isInteger(gap) && gap >= 1 && gap <= max;
        if (typeof c?.console_accepts === "boolean" && c.console_accepts !== valid)
          ctx.err(`case ${name}.console_accepts`, `expected ${valid} for channel_gap_ms ${show(gap)} (console accepts integers in 1..=${max}), got ${c.console_accepts}`);
      }
    }
  },
  {
    name: "case-reject-has-no-outage",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        if (c?.console_accepts === false && c.last_outage !== null)
          ctx.err(`case ${name}.last_outage`, `must be null when the gap is rejected (no proved outage), got ${show(c.last_outage)}`);
      }
    }
  },
  {
    name: "case-accept-has-outage",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        if (c?.console_accepts === true && !isObj(c.last_outage))
          ctx.err(`case ${name}.last_outage`, `must be a 3-key outage object when the gap is accepted, got ${show(c.last_outage)}`);
      }
    }
  },
  {
    name: "case-outage-key-set",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        const o = c?.last_outage;
        if (!isObj(o)) continue;
        const want = ctx.f.wire?.last_outage_keys ?? [];
        if (!sameSet(Object.keys(o), want))
          ctx.err(`case ${name}.last_outage`, `expected exactly ${want.join(", ")}, got ${Object.keys(o).join(", ")}`);
      }
    }
  },
  {
    name: "case-outage-away",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        const o = c?.last_outage;
        if (!isObj(o)) continue;
        const expected = isInteger(c.console_gap_ms)
          ? Math.min(c.console_gap_ms, c.channel_gap_ms)
          : c.channel_gap_ms;
        if (!isU64(o.away_ms) || o.away_ms !== expected)
          ctx.err(`case ${name}.last_outage.away_ms`, `expected ${expected} ms (the winning gap), got ${show(o.away_ms)}`);
      }
    }
  },
  {
    name: "case-outage-back-at",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        const o = c?.last_outage;
        if (!isObj(o)) continue;
        const path = `case ${name}.last_outage.back_at_ms`;
        if (typeof o.back_at_ms === "string")
          ctx.err(path, `expected a u64 epoch-ms number, NEVER an ISO string; got ${show(o.back_at_ms)}`);
        else if (!isU64(o.back_at_ms))
          ctx.err(path, `expected a u64 epoch-ms integer, got ${show(o.back_at_ms)}`);
      }
    }
  },
  {
    name: "case-outage-source",
    check(ctx) {
      const allowed = ctx.f.wire?.source_values ?? [];
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        const o = c?.last_outage;
        if (isObj(o) && !allowed.includes(o.source))
          ctx.err(`case ${name}.last_outage.source`, `expected one of ${allowed.join(" | ")}, got ${show(o.source)}`);
      }
    }
  },
  {
    name: "case-both-sources",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        if (!isInteger(c?.console_gap_ms)) continue;
        const o = c.last_outage;
        if (isObj(o) && o.source !== "console")
          ctx.err(`case ${name}.last_outage.source`, `console pair wins over the device gap (wire.precedence), got ${show(o.source)}`);
      }
    }
  },
  {
    name: "case-web-types",
    check(ctx) {
      const allowed = ctx.f.wire?.source_values ?? [];
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        if (Object.hasOwn(c ?? {}, "web_text") && c.web_text !== null && (typeof c.web_text !== "string" || c.web_text.length === 0))
          ctx.err(`case ${name}.web_text`, `expected null or a non-empty string, got ${show(c.web_text)}`);
        if (Object.hasOwn(c ?? {}, "web_attribute") && c.web_attribute !== null && !allowed.includes(c.web_attribute))
          ctx.err(`case ${name}.web_attribute`, `expected null or one of ${allowed.join(" | ")}, got ${show(c.web_attribute)}`);
        if (c?.console_accepts === false && Object.hasOwn(c, "web_text") && c.web_text !== null)
          ctx.err(`case ${name}.web_text`, `a rejected gap must draw no line, got ${show(c.web_text)}`);
      }
    }
  },
  {
    name: "case-web-floor",
    check(ctx) {
      const floor = ctx.f.constants?.recovery_floor_ms;
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        const o = c?.last_outage;
        if (!isObj(o) || !Object.hasOwn(c, "web_text")) continue;
        if (o.away_ms < floor && c.web_text !== null)
          ctx.err(`case ${name}.web_text`, `expected null below the ${floor} ms web floor, got ${show(c.web_text)}`);
        if (o.away_ms >= floor && c.web_text === null && !c.restart_inside_gap)
          ctx.err(`case ${name}.web_text`, `expected a non-null line at or above the ${floor} ms floor, got null`);
      }
    }
  },
  {
    name: "case-restart",
    check(ctx) {
      for (const [name, c] of Object.entries(ctx.f.cases ?? {})) {
        if (name !== "restart_inside_gap" && !Object.hasOwn(c ?? {}, "duration_shown")) continue;
        const o = c?.last_outage;
        const path = `case ${name}`;
        if (c.duration_shown !== false)
          ctx.err(`${path}.duration_shown`, "a console restart inside the gap must withhold the duration (duration_shown: false)");
        if (typeof c.web_text !== "string" || c.web_text.length === 0 || c.web_text.includes("back after"))
          ctx.err(`${path}.web_text`, "restart must still draw a sentence with no duration (no \"back after\")");
        if (!isObj(o)) continue;
        const begin = o.back_at_ms - o.away_ms;
        if (!isInteger(c.console_restarted_at_ms) || !(c.console_restarted_at_ms > begin && c.console_restarted_at_ms <= o.back_at_ms))
          ctx.err(`${path}.console_restarted_at_ms`, `must lie in (${begin}, ${o.back_at_ms}] (restart inside the gap), got ${show(c.console_restarted_at_ms)}`);
      }
    }
  }
];

export function validateFixture(fixture) {
  const errors = [];
  const ctx = {
    f: fixture ?? {},
    err(path, message) {
      errors.push({ path, message });
    }
  };
  for (const rule of RULES) rule.check(ctx);
  return {
    errors,
    rules: RULES.length,
    cases: Object.keys(ctx.f.cases ?? {}).length
  };
}

function main(argv) {
  let fixturePath = DEFAULT_FIXTURE;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--fixture" && argv[i + 1]) fixturePath = argv[++i];
    else {
      console.error(`c6-contract: unknown argument ${argv[i]} (use: --fixture <path>)`);
      return 2;
    }
  }
  let fixture;
  try {
    fixture = JSON.parse(readFileSync(fixturePath, "utf8"));
  } catch (e) {
    console.error(`c6-contract: cannot read fixture ${fixturePath}: ${e.message}`);
    return 2;
  }
  const result = validateFixture(fixture);
  if (result.errors.length) {
    console.log(`c6-contract: FAIL — ${result.errors.length} error(s) in ${fixturePath}`);
    for (const e of result.errors) console.log(`  ${e.path}: ${e.message}`);
    return 1;
  }
  console.log(`c6-contract: PASS — ${result.rules} rules, ${result.cases} cases, ${fixturePath}`);
  return 0;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  process.exitCode = main(process.argv.slice(2));
}
