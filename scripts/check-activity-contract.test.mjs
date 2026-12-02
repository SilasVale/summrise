import assert from "node:assert/strict";
import {
  cpSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  checkFixtures,
  checkImports,
  validateSchema,
  validateFixture,
} from "./check-activity-contract.mjs";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));
const contractDir = join(repoRoot, "device/activity-contract/v1");
const fixturesDir = join(contractDir, "fixtures");
const manifest = JSON.parse(readFileSync(join(fixturesDir, "manifest.json"), "utf8"));
const schemas = new Map(
  ["workspace.schema.json", "activity.schema.json"].map((name) => [
    name,
    JSON.parse(readFileSync(join(contractDir, name), "utf8")),
  ]),
);

function loadFixture(name) {
  return JSON.parse(readFileSync(join(fixturesDir, name), "utf8"));
}

function mutateFixture(name, mutate) {
  const fixture = structuredClone(loadFixture(name));
  mutate(fixture);
  return fixture;
}

function expectFixtureRejected(name, mutate, pattern) {
  const entry = manifest.fixtures.find((candidate) => candidate.file === name);
  assert.throws(
    () => validateFixture(mutateFixture(name, mutate), entry, schemas),
    pattern,
  );
}

function withCopiedContract(run) {
  const directory = mkdtempSync(join(tmpdir(), "activity-contract-"));
  try {
    cpSync(contractDir, directory, { recursive: true });
    run(directory);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

test("canonical manifest and every fixture pass", () => {
  const result = checkFixtures({ contractDir });
  assert.equal(result.fixtures, manifest.fixtures.length);
  assert.equal(result.fixtures, 11);
});

test("manifest exactly matches the sorted, duplicate-free fixture files on disk", () => {
  const cases = [
    {
      name: "extra file",
      pattern: /manifest.*disk|disk.*manifest|extra/i,
      mutate(directory) {
        writeFileSync(join(directory, "fixtures/extra.json"), "{}\n");
      },
    },
    {
      name: "missing file",
      pattern: /manifest.*disk|disk.*manifest|missing/i,
      mutate(directory) {
        rmSync(join(directory, "fixtures", manifest.fixtures[0].file));
      },
    },
    {
      name: "duplicate entry",
      pattern: /duplicate/i,
      mutate(directory) {
        const copy = structuredClone(manifest);
        copy.fixtures.splice(1, 0, structuredClone(copy.fixtures[0]));
        writeFileSync(join(directory, "fixtures/manifest.json"), JSON.stringify(copy));
      },
    },
    {
      name: "unsorted entries",
      pattern: /sorted/i,
      mutate(directory) {
        const copy = structuredClone(manifest);
        copy.fixtures.reverse();
        writeFileSync(join(directory, "fixtures/manifest.json"), JSON.stringify(copy));
      },
    },
  ];

  for (const { name, pattern, mutate } of cases) {
    withCopiedContract((directory) => {
      mutate(directory);
      assert.throws(() => checkFixtures({ contractDir: directory }), pattern, name);
    });
  }
});

test("device identity requires a boot, matching key, and numeric adapter call id", () => {
  const mutations = [
    [(fixture) => { fixture.source_boot = ""; }, /source_boot|identity/i],
    [(fixture) => { fixture.canonical.event.source_boot = "other-boot"; }, /source_boot|identity/i],
    [(fixture) => { fixture.canonical.event.key = "wrong:7"; }, /key|identity/i],
    [(fixture) => { fixture.canonical.event.call_id = null; }, /call_id|adapter/i],
  ];
  for (const [mutate, pattern] of mutations) {
    expectFixtureRejected("workspace-browser-refused.json", mutate, pattern);
  }
});

test("fixture kinds require their complete projection or adapter sections", () => {
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { delete fixture.facts; },
    /facts|required/i,
  );
  expectFixtureRejected(
    "workspace-browser-refused.json",
    (fixture) => { delete fixture.canonical; },
    /canonical|required/i,
  );
});

test("duplicate boot-scoped event keys fail", () => {
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => {
      fixture.expected.events.push(structuredClone(fixture.expected.events[0]));
      fixture.expected.counts.calls = 2;
    },
    /duplicate.*key|key.*duplicate/i,
  );
});

test("closed schema version, status, and group enums reject mutations", () => {
  expectFixtureRejected(
    "workspace-browser-refused.json",
    (fixture) => { fixture.schema_version = 2; },
    /schema_version|const/i,
  );
  expectFixtureRejected(
    "workspace-browser-refused.json",
    (fixture) => { fixture.canonical.event.status = "denied"; },
    /status|enum/i,
  );
  expectFixtureRejected(
    "workspace-browser-refused.json",
    (fixture) => { fixture.canonical.event.group = "web"; },
    /group|enum/i,
  );
});

test("workspace Session state uses the closed v1 vocabulary", () => {
  for (const state of ["created", "idle", "working", "closed", "unknown"]) {
    assert.doesNotThrow(() => validateFixture(
      mutateFixture("workspace-running-update.json", (fixture) => {
        fixture.expected.sessions[0].state = state;
      }),
      manifest.fixtures.find((entry) => entry.file === "workspace-running-update.json"),
      schemas,
    ), state);
  }
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.sessions[0].state = "paused"; },
    /sessions.*state|state.*enum/i,
  );
});

test("workspace counts cannot omit returned events or exceed the total", () => {
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.counts.calls = 0; },
    /counts\.calls/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.counts.failures = 2; },
    /failures/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.counts.refusals = 2; },
    /refusals/i,
  );
});

test("workspace truncation agrees with audit cuts and capped output", () => {
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => {
      fixture.facts.audit_truncated = true;
      fixture.expected.truncated = false;
    },
    /truncat/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.truncated = true; },
    /truncat|cap/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.counts.calls = 2; },
    /truncat|cap/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.query.limit = 0; },
    /limit|cap/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.query.limit = 51; },
    /limit|maximum/i,
  );
});

test("whole-window failure and refusal counts include returned events", () => {
  for (const [status, field] of [["failed", "failures"], ["refused", "refusals"]]) {
    expectFixtureRejected(
      "workspace-running-update.json",
      (fixture) => {
        fixture.expected.events[0].status = status;
        fixture.expected.counts[field] = 0;
      },
      new RegExp(`${field}|returned`, "i"),
    );
  }
});

test("unreadable audit requires empty events and zero whole-window counts", () => {
  expectFixtureRejected(
    "workspace-empty-unreadable.json",
    (fixture) => {
      const event = structuredClone(loadFixture("workspace-running-update.json").expected.events[0]);
      event.session = null;
      fixture.time_labels[String(event.at_ms)] = { time: event.time, date_time: "2023-11-14 22:13:20" };
      fixture.expected.events.push(event);
      fixture.expected.counts.calls = 1;
    },
    /unreadable|audit/i,
  );
  for (const field of ["calls", "failures", "refusals"]) {
    expectFixtureRejected(
      "workspace-empty-unreadable.json",
      (fixture) => { fixture.expected.counts[field] = 1; },
      /unreadable|audit/i,
    );
  }
});

test("workspace Machine and missing-Session selection invariants are enforced", () => {
  expectFixtureRejected(
    "workspace-empty-unreadable.json",
    (fixture) => { fixture.expected.machine_work = false; },
    /machine_work|selection/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.machine_work = true; },
    /machine_work|selection/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => {
      fixture.query.requested_session = "missing";
      fixture.expected.missing_session = false;
    },
    /missing_session|selection/i,
  );
});

test("missing Session must be absent from sessions and have zero counts", () => {
  function prepareMissing(fixture, requested = "missing") {
    fixture.query.requested_session = requested;
    fixture.expected.selected_session = null;
    fixture.expected.machine_work = false;
    fixture.expected.missing_session = true;
    fixture.expected.events = [];
    fixture.expected.counts = { calls: 0, failures: 0, refusals: 0 };
  }

  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { prepareMissing(fixture, "session-fixture"); },
    /missing_session|sessions|missing Session/i,
  );
  for (const field of ["calls", "failures", "refusals"]) {
    expectFixtureRejected(
      "workspace-running-update.json",
      (fixture) => {
        prepareMissing(fixture);
        fixture.expected.counts[field] = 1;
      },
      /missing_session|missing Session/i,
    );
  }
});

test("every displayed event time has its exact fixed time label", () => {
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { delete fixture.time_labels["1700000000000"]; },
    /time_labels|time label/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.time_labels["1700000000000"].time = "00:00:00"; },
    /time_labels|time label/i,
  );
});

test("Workspace adapter output must preserve canonical Browser and refusal semantics", () => {
  expectFixtureRejected(
    "workspace-browser-refused.json",
    (fixture) => { fixture.expected_workspace.group = "other"; },
    /expected_workspace|adapter/i,
  );
  expectFixtureRejected(
    "workspace-browser-refused.json",
    (fixture) => { fixture.expected_workspace.status = "failed"; },
    /expected_workspace|adapter/i,
  );
});

test("Activity adapter output must map Browser to other and ended refusal to failed", () => {
  expectFixtureRejected(
    "activity-browser-refused.json",
    (fixture) => { fixture.expected_activity.group = "browser"; },
    /expected_activity|adapter/i,
  );
  expectFixtureRejected(
    "activity-browser-refused.json",
    (fixture) => { fixture.expected_activity.status = "refused"; },
    /expected_activity|adapter/i,
  );
  expectFixtureRejected(
    "activity-terminal-refused.json",
    (fixture) => { fixture.expected_activity.session = ""; },
    /expected_activity|adapter/i,
  );
});

test("invalid nested Session, transaction, audit, and event array elements fail", () => {
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.facts.sessions[0].id = 7; },
    /sessions/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.facts.txns[0].calls = "1"; },
    /txns/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.facts.audit[0].id = "7"; },
    /audit/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { delete fixture.expected.events[0].source_boot; },
    /events|source_boot/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.events[0].status = "denied"; },
    /events|status/i,
  );
  expectFixtureRejected(
    "workspace-running-update.json",
    (fixture) => { fixture.expected.sessions[0].id = 1; },
    /sessions/i,
  );
});

test("schema items validates every array element", () => {
  const schema = { type: "array", items: { type: "integer" } };
  assert.doesNotThrow(() => validateSchema([1, 2], schema));
  assert.throws(() => validateSchema([1, "2"], schema), /items/i);
});

test("schema prefixItems is positional and items:false forbids extra elements", () => {
  const schema = {
    type: "array",
    prefixItems: [{ const: "head" }, { type: "integer" }],
    items: false,
  };
  assert.doesNotThrow(() => validateSchema(["head", 2], schema));
  assert.throws(() => validateSchema([2, "head"], schema), /prefixItems/i);
  assert.throws(() => validateSchema(["head", 2, true], schema), /items/i);
});

test("schema enforces local refs, patterns, uniqueItems, and additionalProperties", () => {
  const schema = {
    type: "object",
    $defs: { identifier: { type: "string", pattern: "^[a-z]+$" } },
    properties: {
      id: { $ref: "#/$defs/identifier" },
      tags: { type: "array", uniqueItems: true },
    },
    required: ["id", "tags"],
    additionalProperties: false,
  };
  assert.doesNotThrow(() => validateSchema({ id: "abc", tags: ["a", "b"] }, schema));
  assert.throws(() => validateSchema({ id: "A", tags: [] }, schema), /pattern/i);
  assert.throws(() => validateSchema({ id: "abc", tags: ["a", "a"] }, schema), /uniqueItems/i);
  assert.throws(() => validateSchema({ id: "abc", tags: [], extra: true }, schema), /additionalProperties/i);
});

test("schema rejects unsupported keywords instead of silently skipping them", () => {
  assert.throws(
    () => validateSchema("abc", { type: "string", minLength: 2 }),
    /unsupported.*minLength|minLength.*unsupported/i,
  );
});

test("production import guard allows the complete safe std module allowlist", () => {
  const modules = [
    "collections", "cmp", "convert", "error", "fmt", "iter", "marker", "mem",
    "num", "ops", "option", "result", "slice", "str", "string", "vec",
  ];
  for (const module of modules) {
    assert.doesNotThrow(() => checkImports(`use std::${module};\n`), module);
  }
});

test("production import guard allows grouped safe std roots and nested groups", () => {
  const snippets = [
    "use std::{collections::BTreeMap, fmt};",
    "use std::{collections::{BTreeMap, HashMap}, fmt::{self, Display}};",
  ];
  for (const snippet of snippets) {
    assert.doesNotThrow(() => checkImports(snippet), snippet);
  }
});

test("production import guard denies bare std imports", () => {
  assert.throws(() => checkImports("use std;"), /std|allowlist|denied/i);
});

test("production import guard denies aliased allowlisted roots across two hops", () => {
  const snippets = [
    "use std as hidden; use hidden::fs;",
    "use std::{self as hidden}; use hidden::fs;",
    "use std as hidden; use hidden::net;",
    "use serde as hidden; use hidden::fs;",
    "use serde_json as hidden; use hidden::net;",
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /std|serde|allowlist|denied|external/i, snippet);
  }
});

test("production import guard denies unsafe std modules inside root groups", () => {
  const snippets = [
    "use std::{fmt, fs};",
    "use std::{collections::BTreeMap, net::TcpStream};",
    "use std as hidden; hidden::net::TcpStream;",
    "use std::{self as hidden}; hidden::net::TcpStream;",
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /std|allowlist|denied/i, snippet);
  }
});

test("production import guard allows self, serde, serde_json, prelude, and local types", () => {
  assert.doesNotThrow(() => checkImports(`
    use self::local::Thing;
    use serde::{Deserialize, Serialize};
    use serde_json::{json, to_string, Value};
    use std::collections::{BTreeMap, HashMap};
    use std::fmt;
    struct Thing;
    enum LocalError { Missing }
    impl Thing {
      fn make() -> Self { Thing }
      fn render(&self) -> Option<String> { None }
    }
    fn run() -> Result<Vec<String>, LocalError> {
      let _ = LocalError::Missing;
      let _ = Thing::make();
      let _ = serde_json::to_string(&json!({"ok": true}));
      Ok(Vec::new())
    }
  `));
});

test("production import guard denies source/file inclusion macros after normalization", () => {
  const snippets = [
    'include!("impure.rs");',
    'include ! ("impure.rs");',
    'include /* gap */ ! /* gap */ ("impure.rs");',
    'include_str!("fixture.txt");',
    'include_str ! ("fixture.txt");',
    'include_str/* gap */!("fixture.txt");',
    'include_bytes!("fixture.bin");',
    'include_bytes ! ("fixture.bin");',
    'include_bytes/* gap */!("fixture.bin");',
    'include_concat!("impure", ".rs");',
    'include_from_file!("impure.rs");',
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /include|source\/file|inclusion|denied/i, snippet);
  }
});

test("production import guard denies direct, spaced, and conditional path attributes", () => {
  const snippets = [
    '#[path = "impure.rs"] mod impure;',
    '#[path="impure.rs"] mod impure;',
    '#[ path = "impure.rs" ] mod impure;',
    '#[path /* gap */ = /* gap */ "impure.rs"] mod impure;',
    '#[path = concat!("impure", ".rs")] mod impure;',
    '#[cfg_attr(unix, path = "impure.rs")] mod impure;',
    '#[r#path = "impure.rs"] mod impure;',
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /path.*attribute|attribute.*path|denied/i, snippet);
  }
});

test("production import guard denies unsafe std I/O, network, process, env, and time", () => {
  const snippets = [
    "std::fs::read(\"file\");",
    "std :: fs :: read(\"file\");",
    "std /* gap */ :: /* gap */ fs :: read(\"file\");",
    "use std::net::TcpStream;",
    "use std::process::Command;",
    "use std::env;",
    "std::env::var(\"HOME\");",
    "use std::time::SystemTime;",
    "use std::io::{Read, Write};",
    "use std::thread;",
    "use std::sync::Mutex;",
    "use std::path::Path;",
    "use std::ffi::CString;",
    "use std::os::unix::fs::MetadataExt;",
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /std|allowlist|denied/i, snippet);
  }
});

test("production import guard denies every crate and super reference", () => {
  const snippets = [
    "use crate::panel;",
    "crate::panel::render();",
    "crate :: panel :: render();",
    "crate /* gap */ :: /* gap */ panel :: render();",
    "use super::fsutil;",
    "super::identity::id();",
    "super :: identity :: id();",
    "super /* gap */ :: /* gap */ identity :: id();",
    "super::some_module::thing();",
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /crate|super|parent/i, snippet);
  }
});

test("production import guard denies external runtime and wall-clock facilities", () => {
  const snippets = [
    "use maud::html;",
    "use axum::Router;",
    "use tokio::task;",
    "use chrono::Utc;",
    "use summrise_ui::Button;",
    "fn now() -> SystemTime { unimplemented!() }",
    "fn now() -> Instant { unimplemented!() }",
    "fn local() -> Local { unimplemented!() }",
    "fn utc() -> Utc { unimplemented!() }",
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /forbidden|denied|allowlist/i, snippet);
  }
});

test("production import guard denies credential, policy, and registry identifiers", () => {
  const identifiers = [
    "panel_token", "AppState", "Audit", "PtyRegistry", "BrowserRegistry",
    "TxnRegistry", "Holder", "Grant",
  ];
  for (const identifier of identifiers) {
    assert.throws(
      () => checkImports(`fn forbidden(value: &${identifier}) {}\n`),
      /forbidden|credential|policy/i,
      identifier,
    );
  }
});

test("production import guard denies reader/writer helpers, including serde_json", () => {
  const snippets = [
    "serde_json::from_reader(reader);",
    "serde_json::to_writer(writer, &value);",
    "use serde_json::{from_reader, to_writer};",
    "reader.read_to_string(&mut text);",
    "writer.write_all(bytes);",
    "use std::io::BufReader;",
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /reader|writer|I.O|denied/i, snippet);
  }
});

test("production import guard checks forbidden identifiers inside allowlisted use trees", () => {
  const snippets = [
    "use std::collections::Audit;",
    "use self::panel_token;",
    "use serde::SystemTime;",
  ];
  for (const snippet of snippets) {
    assert.throws(() => checkImports(snippet), /forbidden|credential|policy|denied/i, snippet);
  }
});

test("production import guard ignores comments, strings, raw strings, and char literals", () => {
  assert.doesNotThrow(() => checkImports(`
    // use crate::panel; std::fs::read panel_token
    /* use super::identity; std::process::Command */
    const TEXT: &str = "use crate::panel; std::env::var";
    const RAW: &str = r#"use super::fsutil; std::net::TcpStream"#;
    const BRACE: char = '{';
    // include!("impure.rs"); #[path = "impure.rs"]
    const INCLUDED: &str = "include_bytes!(\"fixture.bin\"); #[cfg_attr(unix, path = \"x.rs\")]";
  `));
});

test("production import guard explicitly excludes the cfg(test) module", () => {
  assert.doesNotThrow(() => checkImports(`
    use std::collections::BTreeMap;
    #[cfg(test)]
    mod tests {
      use crate::panel;
      use std::fs;
      fn helper() { super::some_module::thing(); }
    }
    fn production(values: &BTreeMap<String, String>) -> usize { values.len() }
  `));
});

test("checked-in production activity_contract source passes the import guard", () => {
  const source = readFileSync(join(repoRoot, "device/device/src/activity_contract.rs"), "utf8");
  assert.doesNotThrow(() => checkImports(source, { fileName: "activity_contract.rs" }));
});
