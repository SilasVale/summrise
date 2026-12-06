// Tests for the C6 contract parity gate. Every rule has a mutation proof: flip one
// fact in a deep clone of the canonical fixture and require a precise failure.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { DEFAULT_FIXTURE, RULES, validateFixture } from "./check-c6-contract.mjs";

const canonical = () => JSON.parse(readFileSync(DEFAULT_FIXTURE, "utf8"));
const messages = (f) =>
  validateFixture(f)
    .errors.map((e) => `${e.path}: ${e.message}`)
    .join("\n");

const ISO = "2026-11-08T10:20:00.000Z";
const threeKeyOutage = (source = "device", away = 2460000) => ({
  away_ms: away,
  back_at_ms: 1794133200000,
  source
});

test("the canonical fixture passes every rule", () => {
  const result = validateFixture(canonical());
  assert.deepEqual(result.errors, [], messages(canonical()));
  assert.equal(result.rules, RULES.length);
  assert.ok(result.rules >= 20, `expected >=20 rules, got ${result.rules}`);
  assert.ok(result.cases >= 9, `expected >=9 cases, got ${result.cases}`);
});

// [name, mutation, expected error path prefix]
const mutations = [
  ["schema version", (f) => (f.schema = "c6-contract-fixture/2"), "schema:"],
  ["wire key", (f) => (f.wire.key = "gap_ms"), "wire.key:"],
  ["outage key set", (f) => f.wire.last_outage_keys.pop(), "wire.last_outage_keys:"],
  ["source enum set", (f) => f.wire.source_values.push("journal"), "wire.source_values:"],
  ["precedence order", (f) => f.wire.precedence.reverse(), "wire.precedence:"],
  ["day constant", (f) => (f.constants.day_ms = 999), "constants.day_ms:"],
  ["floor constant", (f) => (f.constants.recovery_floor_ms = 1), "constants.recovery_floor_ms:"],
  ["max-gap constant", (f) => (f.constants.max_channel_gap_ms = 1), "constants.max_channel_gap_ms:"],
  ["over-max constant", (f) => (f.constants.over_max_channel_gap_ms = f.constants.max_channel_gap_ms), "constants.over_max_channel_gap_ms:"],
  ["parity gate status", (f) => (f.parity_gate.status = "skipped"), "parity_gate.status:"],
  ["parity gate in-tree flag", (f) => (f.parity_gate.script_in_tree = false), "parity_gate.script_in_tree:"],
  ["parity gate script name", (f) => (f.parity_gate.script = "scripts/nope.mjs"), "parity_gate.script:"],
  ["return epoch-ms is a number", (f) => (f.return_instant.epoch_ms = ISO), "return_instant.epoch_ms:"],
  ["return epoch-ms matches ISO", (f) => (f.return_instant.iso = "2026-11-08T10:21:00.000Z"), "return_instant.iso:"],
  ["return title contract", (f) => (f.return_instant.web_title = ""), "return_instant.web_title:"],
  ["nested gap fails", (f) => { const c = f.cases.valid_41m; c.nested = { channel_gap_ms: c.channel_gap_ms }; delete c.channel_gap_ms; }, "case valid_41m.channel_gap_ms:"],
  ["absent gap fails", (f) => delete f.cases.floor_2m.channel_gap_ms, "case floor_2m.channel_gap_ms:"],
  ["fractional gap fails", (f) => (f.cases.valid_41m.channel_gap_ms = 2460000.5), "case valid_41m.channel_gap_ms:"],
  ["negative gap must be rejected", (f) => (f.cases.negative.console_accepts = true), "case negative.console_accepts:"],
  ["accepted gap must be positive", (f) => (f.cases.zero.console_accepts = true), "case zero.console_accepts:"],
  ["upper boundary inclusive", (f) => (f.cases.exactly_30d.console_accepts = false), "case exactly_30d.console_accepts:"],
  ["over-max boundary rejected", (f) => (f.cases.over_30d.console_accepts = true), "case over_30d.console_accepts:"],
  ["rejected gap has no outage", (f) => (f.cases.negative.last_outage = threeKeyOutage()), "case negative.last_outage:"],
  ["accepted gap has an outage", (f) => (f.cases.floor_2m.last_outage = null), "case floor_2m.last_outage:"],
  ["outage has exactly three keys", (f) => (f.cases.valid_41m.last_outage.extra = 1), "case valid_41m.last_outage:"],
  ["away_ms matches the gap", (f) => (f.cases.valid_41m.last_outage.away_ms = 1), "case valid_41m.last_outage.away_ms:"],
  ["back_at_ms is epoch-ms, not ISO", (f) => (f.cases.valid_41m.last_outage.back_at_ms = ISO), "case valid_41m.last_outage.back_at_ms:"],
  ["source is an enum value", (f) => (f.cases.valid_41m.last_outage.source = "journal"), "case valid_41m.last_outage.source:"],
  ["both sources: console wins", (f) => (f.cases.both_sources.last_outage.source = "device"), "case both_sources.last_outage.source:"],
  ["both sources: shorter away_ms", (f) => (f.cases.both_sources.last_outage.away_ms = 2460000), "case both_sources.last_outage.away_ms:"],
  ["web floor suppresses 2 m", (f) => (f.cases.floor_2m.web_text = "back after 2 m"), "case floor_2m.web_text:"],
  ["web_text type", (f) => (f.cases.valid_41m.web_text = 41), "case valid_41m.web_text:"],
  ["web_attribute type", (f) => (f.cases.valid_41m.web_attribute = "journal"), "case valid_41m.web_attribute:"],
  ["restart withholds duration", (f) => (f.cases.restart_inside_gap.duration_shown = true), "case restart_inside_gap.duration_shown:"],
  ["restart still draws a sentence", (f) => (f.cases.restart_inside_gap.web_text = null), "case restart_inside_gap.web_text:"],
  ["restart begins inside the gap", (f) => (f.cases.restart_inside_gap.console_restarted_at_ms = 1), "case restart_inside_gap.console_restarted_at_ms:"],
  ["both-sources case must exist", (f) => delete f.cases.both_sources, "cases.both_sources:"],
  ["restart case must exist", (f) => delete f.cases.restart_inside_gap, "cases.restart_inside_gap:"]
];

for (const [name, mutate, expected] of mutations) {
  test(`FAIL mutation: ${name}`, () => {
    const fixture = canonical();
    mutate(fixture);
    const out = messages(fixture);
    assert.ok(out.includes(expected), `mutation "${name}" was not caught by ${expected}\n${out}`);
  });
}

test("CLI: canonical fixture exits 0 with a PASS line", () => {
  const run = spawnSync(process.execPath, ["scripts/check-c6-contract.mjs"], {
    cwd: new URL("..", import.meta.url).pathname,
    encoding: "utf8"
  });
  assert.equal(run.status, 0, run.stdout + run.stderr);
  assert.match(run.stdout, /c6-contract: PASS/);
});

test("CLI: a mutated fixture exits 1 with a precise message", () => {
  const dir = mkdtempSync(join(tmpdir(), "c6-parity-"));
  try {
    const fixture = canonical();
    fixture.cases.valid_41m.last_outage.back_at_ms = ISO;
    const path = join(dir, "mutated.json");
    writeFileSync(path, JSON.stringify(fixture));
    const run = spawnSync(
      process.execPath,
      ["scripts/check-c6-contract.mjs", "--fixture", path],
      { cwd: new URL("..", import.meta.url).pathname, encoding: "utf8" }
    );
    assert.equal(run.status, 1, run.stdout + run.stderr);
    assert.match(run.stdout, /c6-contract: FAIL/);
    assert.match(run.stdout, /case valid_41m\.last_outage\.back_at_ms:/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
