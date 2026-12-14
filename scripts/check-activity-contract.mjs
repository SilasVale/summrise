import { readFileSync, readdirSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));
const defaultContractDir = join(repoRoot, "device/activity-contract/v1");
const defaultSourceFile = join(repoRoot, "device/device/src/activity_contract.rs");
const defaultSourceDir = join(repoRoot, "device/device/src/activity_contract");

// The `tool_verb` map lives in the contract module tree, not necessarily in the root file:
// the split moved it to a submodule. The root file stays the one the imports check reads.
function readContractTree() {
  const files = readdirSync(defaultSourceDir)
    .filter((name) => name.endsWith(".rs"))
    .sort()
    .map((name) => join(defaultSourceDir, name));
  return [defaultSourceFile, ...files].map((file) => readFileSync(file, "utf8")).join("\n");
}
const groups = ["terminal", "browser", "files", "runs", "other"];
const statuses = ["running", "ok", "failed", "refused", "unknown"];
const supportedSchemaKeywords = new Set([
  "$defs",
  "$ref",
  "type",
  "properties",
  "required",
  "additionalProperties",
  "enum",
  "const",
  "minimum",
  "maximum",
  "minItems",
  "maxItems",
  "uniqueItems",
  "items",
  "prefixItems",
  "pattern",
]);
const allowedStdModules = new Set([
  "collections", "cmp", "convert", "error", "fmt", "iter", "marker", "mem",
  "num", "ops", "option", "result", "slice", "str", "string", "vec",
]);
const safePathRoots = new Set(["Self", "String", "Option", "Result", "Vec", "str"]);
const forbiddenIdentifiers = [
  "panel_token", "PanelFacts", "AppState", "Audit", "PtyRegistry", "BrowserRegistry",
  "TxnRegistry", "Holder", "Grant", "maud", "axum", "tokio", "chrono", "summrise_ui",
  "SystemTime", "Instant", "Local", "Utc", "TZ",
];
const readerWriterIdentifiers = /\b(?:from_reader|to_writer|read_to_string|read_to_end|read_line|BufReader|BufWriter)\b/;
const readerWriterMethods = /\.\s*(?:read|read_exact|write|write_all|flush)\s*\(/;
const environmentMacros = /\b(?:env|option_env)\s*!/;
const sourceInclusionMacros = /\b(?:r#)?include(?:_[A-Za-z_]\w*)?\s*!/;
const pathAttributes = /#\s*\[[^\]]*\b(?:r#)?path\s*=/s;
const toolVerbs = new Map([
  ["runs.exec", "run a command"],
  ["runs.get", "read a run"],
  ["runs.list", "list runs"],
  ["runs.status", "check a run's status"],
  ["forward.add", "add a forward rule"],
  ["forward.remove", "remove a forward rule"],
  ["forward.list", "list forward rules"],
  ["terminal.open", "open a terminal"],
  ["terminal.create", "open a terminal"],
  ["terminal.write", "type into a terminal"],
  ["terminal.read", "read a terminal"],
  ["terminal.close", "close a terminal"],
  ["files.read", "read a file"],
  ["files.write", "write a file"],
  ["files.list", "list files"],
  ["screen.capture", "look at the screen"],
  ["state.get", "read device state"],
  ["browser.open", "open a browser"],
  ["browser.navigate", "navigate a browser"],
  ["monitor.add", "watch an endpoint"],
  ["monitor.list", "list watches"],
  ["monitor.probe", "probe an endpoint"],
  ["monitor.remove", "stop watching an endpoint"],
  ["monitor.status", "read a watch's status"],
]);
// Exact strings shared byte-for-byte with activity_contract.rs::tool_verb.
const requiredToolVerbs = new Map([
  ["runs.exec", "run a command"],
  ["runs.list", "list runs"],
  ["runs.get", "read a run"],
  ["runs.status", "check a run's status"],
  ["forward.add", "add a forward rule"],
  ["forward.remove", "remove a forward rule"],
  ["forward.list", "list forward rules"],
  ["monitor.add", "watch an endpoint"],
  ["monitor.remove", "stop watching an endpoint"],
  ["monitor.list", "list watches"],
  ["monitor.probe", "probe an endpoint"],
  ["monitor.status", "read a watch's status"],
  ["screen.capture", "look at the screen"],
  ["state.get", "read device state"],
]);

class ContractError extends Error {
  constructor(message) {
    super(message);
    this.name = "ContractError";
  }
}

function fail(path, message) {
  throw new ContractError(`${path}: ${message}`);
}

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function propertyPath(path, key) {
  return /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(key)
    ? `${path}.${key}`
    : `${path}[${JSON.stringify(key)}]`;
}

function parseJson(text, label) {
  try {
    return JSON.parse(text);
  } catch (error) {
    throw new ContractError(`${label}: invalid JSON (${error.message})`);
  }
}

function inspectSchema(schema, path = "$schema", seen = new Set()) {
  if (typeof schema === "boolean") return;
  if (!isObject(schema)) fail(path, "schema must be an object or boolean");
  if (seen.has(schema)) return;
  seen.add(schema);

  for (const keyword of Object.keys(schema)) {
    if (!supportedSchemaKeywords.has(keyword)) {
      fail(path, `unsupported schema keyword '${keyword}'`);
    }
  }
  if ("$ref" in schema) {
    if (typeof schema.$ref !== "string" || !schema.$ref.startsWith("#/")) {
      fail(`${path}.$ref`, "only local JSON-pointer $ref values are supported");
    }
  }
  if ("type" in schema) {
    const types = Array.isArray(schema.type) ? schema.type : [schema.type];
    if (types.length === 0 || types.some((type) => !["null", "boolean", "object", "array", "number", "integer", "string"].includes(type))) {
      fail(`${path}.type`, "unsupported or empty type");
    }
  }
  if ("required" in schema && (!Array.isArray(schema.required) || schema.required.some((key) => typeof key !== "string"))) {
    fail(`${path}.required`, "required must be an array of property names");
  }
  if ("enum" in schema && !Array.isArray(schema.enum)) {
    fail(`${path}.enum`, "enum must be an array");
  }
  for (const keyword of ["minimum", "maximum"]) {
    if (keyword in schema && (typeof schema[keyword] !== "number" || !Number.isFinite(schema[keyword]))) {
      fail(`${path}.${keyword}`, `${keyword} must be a finite number`);
    }
  }
  for (const keyword of ["minItems", "maxItems"]) {
    if (keyword in schema && (!Number.isInteger(schema[keyword]) || schema[keyword] < 0)) {
      fail(`${path}.${keyword}`, `${keyword} must be a non-negative integer`);
    }
  }
  if ("uniqueItems" in schema && typeof schema.uniqueItems !== "boolean") {
    fail(`${path}.uniqueItems`, "uniqueItems must be boolean");
  }
  if ("pattern" in schema) {
    if (typeof schema.pattern !== "string") fail(`${path}.pattern`, "pattern must be a string");
    try {
      new RegExp(schema.pattern);
    } catch (error) {
      fail(`${path}.pattern`, `invalid regular expression (${error.message})`);
    }
  }
  if ("$defs" in schema) {
    if (!isObject(schema.$defs)) fail(`${path}.$defs`, "$defs must be an object");
    for (const [name, definition] of Object.entries(schema.$defs)) {
      inspectSchema(definition, `${path}.$defs.${name}`, seen);
    }
  }
  if ("properties" in schema) {
    if (!isObject(schema.properties)) fail(`${path}.properties`, "properties must be an object");
    for (const [name, definition] of Object.entries(schema.properties)) {
      inspectSchema(definition, `${path}.properties.${name}`, seen);
    }
  }
  if ("additionalProperties" in schema) {
    inspectSchema(schema.additionalProperties, `${path}.additionalProperties`, seen);
  }
  if ("items" in schema) inspectSchema(schema.items, `${path}.items`, seen);
  if ("prefixItems" in schema) {
    if (!Array.isArray(schema.prefixItems)) fail(`${path}.prefixItems`, "prefixItems must be an array");
    schema.prefixItems.forEach((definition, index) => inspectSchema(definition, `${path}.prefixItems[${index}]`, seen));
  }
}

function resolveJsonPointer(root, pointer, path) {
  if (typeof pointer !== "string" || !pointer.startsWith("#/")) {
    fail(path, "only local JSON-pointer $ref values are supported");
  }
  let current = root;
  for (const rawPart of pointer.slice(2).split("/")) {
    const part = rawPart.replace(/~1/g, "/").replace(/~0/g, "~");
    if ((isObject(current) || Array.isArray(current)) && Object.hasOwn(current, part)) {
      current = current[part];
    } else {
      fail(path, `unresolved local $ref '${pointer}'`);
    }
  }
  return current;
}

function matchesType(value, type) {
  switch (type) {
    case "null": return value === null;
    case "boolean": return typeof value === "boolean";
    case "object": return isObject(value);
    case "array": return Array.isArray(value);
    case "number": return typeof value === "number" && Number.isFinite(value);
    case "integer": return typeof value === "number" && Number.isInteger(value);
    case "string": return typeof value === "string";
    default: return false;
  }
}

function validateNode(value, schema, path, rootSchema, refStack = new Set()) {
  if (schema === true) return;
  if (schema === false) fail(path, "value is forbidden by false schema");
  if (!isObject(schema)) fail(path, "schema must be an object or boolean");

  if (Object.hasOwn(schema, "$ref")) {
    if (refStack.has(schema.$ref)) fail(path, `recursive $ref '${schema.$ref}' is not supported`);
    const target = resolveJsonPointer(rootSchema, schema.$ref, `${path}.$ref`);
    validateNode(value, target, path, rootSchema, new Set([...refStack, schema.$ref]));
  }
  if (Object.hasOwn(schema, "type")) {
    const types = Array.isArray(schema.type) ? schema.type : [schema.type];
    if (!types.some((type) => matchesType(value, type))) {
      fail(path, `expected type ${types.join(" or ")}, got ${value === null ? "null" : Array.isArray(value) ? "array" : typeof value}`);
    }
  }
  if (Object.hasOwn(schema, "const") && !isDeepStrictEqual(value, schema.const)) {
    fail(path, `expected const ${JSON.stringify(schema.const)}`);
  }
  if (Object.hasOwn(schema, "enum") && !schema.enum.some((candidate) => isDeepStrictEqual(value, candidate))) {
    fail(path, `value ${JSON.stringify(value)} is not in enum`);
  }
  if (typeof value === "number") {
    if (Object.hasOwn(schema, "minimum") && value < schema.minimum) fail(path, `must be >= ${schema.minimum}`);
    if (Object.hasOwn(schema, "maximum") && value > schema.maximum) fail(path, `must be <= ${schema.maximum}`);
  }
  if (typeof value === "string" && Object.hasOwn(schema, "pattern") && !new RegExp(schema.pattern).test(value)) {
    fail(path, `must match pattern ${schema.pattern}`);
  }
  if (Array.isArray(value)) {
    if (Object.hasOwn(schema, "minItems") && value.length < schema.minItems) fail(path, `must contain at least ${schema.minItems} items`);
    if (Object.hasOwn(schema, "maxItems") && value.length > schema.maxItems) fail(path, `must contain at most ${schema.maxItems} items`);
    if (schema.uniqueItems === true) {
      for (let index = 0; index < value.length; index += 1) {
        if (value.slice(0, index).some((earlier) => isDeepStrictEqual(earlier, value[index]))) {
          fail(`${path}[${index}]`, "duplicate item violates uniqueItems");
        }
      }
    }
    const prefix = schema.prefixItems ?? [];
    prefix.forEach((definition, index) => {
      if (index >= value.length) return;
      try {
        validateNode(value[index], definition, `${path}[${index}]`, rootSchema, refStack);
      } catch (error) {
        if (error instanceof ContractError) throw new ContractError(`${path}[${index}] (prefixItems): ${error.message}`);
        throw error;
      }
    });
    if (Object.hasOwn(schema, "items")) {
      for (let index = prefix.length; index < value.length; index += 1) {
        try {
          validateNode(value[index], schema.items, `${path}[${index}]`, rootSchema, refStack);
        } catch (error) {
          if (error instanceof ContractError) throw new ContractError(`${path}[${index}] (items): ${error.message}`);
          throw error;
        }
      }
    }
  }
  if (isObject(value)) {
    for (const key of schema.required ?? []) {
      if (!Object.hasOwn(value, key)) fail(propertyPath(path, key), "required property is missing");
    }
    const properties = schema.properties ?? {};
    for (const [key, item] of Object.entries(value)) {
      if (Object.hasOwn(properties, key)) {
        validateNode(item, properties[key], propertyPath(path, key), rootSchema, refStack);
      } else if (schema.additionalProperties === false) {
        fail(propertyPath(path, key), "additionalProperties forbids this property");
      } else if (isObject(schema.additionalProperties)) {
        validateNode(item, schema.additionalProperties, propertyPath(path, key), rootSchema, refStack);
      }
    }
  }
}

function validateSchema(value, schema) {
  inspectSchema(schema);
  validateNode(value, schema, "$", schema);
  return true;
}

function assertOnlyKeys(value, allowed, path) {
  for (const key of Object.keys(value)) {
    if (!allowed.has(key)) fail(propertyPath(path, key), "unexpected fixture property");
  }
}

function requireKeys(value, keys, path) {
  for (const key of keys) {
    if (!Object.hasOwn(value, key)) fail(propertyPath(path, key), "required fixture section is missing");
  }
}

function validateManifest(manifest, diskFiles) {
  if (!isObject(manifest) || manifest.schema_version !== 1) fail("manifest.schema_version", "expected schema version 1");
  if (!Array.isArray(manifest.fixtures)) fail("manifest.fixtures", "expected an array");
  const names = manifest.fixtures.map((entry) => entry.file);
  if (new Set(names).size !== names.length) fail("manifest.fixtures", "duplicate fixture file entry");
  const sortedNames = [...names].sort();
  if (!isDeepStrictEqual(names, sortedNames)) fail("manifest.fixtures", "entries must be sorted by file");

  const sortedDiskFiles = [...diskFiles].sort();
  if (!isDeepStrictEqual(sortedNames, sortedDiskFiles)) {
    fail("manifest.fixtures", `fixture list does not exactly match disk files (manifest: ${names.join(", ")}; disk: ${sortedDiskFiles.join(", ")})`);
  }

  const commonKeys = new Set(["file", "kind", "profile", "schema", "input", "expected", "time_labels", "query"]);
  manifest.fixtures.forEach((entry, index) => {
    const path = `manifest.fixtures[${index}]`;
    if (!isObject(entry)) fail(path, "entry must be an object");
    assertOnlyKeys(entry, commonKeys, path);
    for (const key of ["file", "kind", "profile", "schema", "input", "expected", "time_labels"]) {
      if (typeof entry[key] !== "string") fail(`${path}.${key}`, "expected a string");
    }
    if (basename(entry.file) !== entry.file || !entry.file.endsWith(".json") || entry.file === "manifest.json") {
      fail(`${path}.file`, "expected a fixture JSON basename");
    }
    if (entry.time_labels !== "/time_labels") fail(`${path}.time_labels`, "expected /time_labels");

    if (entry.kind === "projection") {
      if (entry.profile !== "workspace" || entry.schema !== "workspace.schema.json") fail(path, "projection fixture must use the workspace profile/schema");
      if (entry.input !== "/facts" || entry.query !== "/query" || entry.expected !== "/expected") fail(path, "projection fixture pointers do not match the contract");
    } else if (entry.kind === "adapter") {
      if (entry.profile === "workspace") {
        if (entry.schema !== "workspace.schema.json" || entry.input !== "/canonical" || entry.expected !== "/expected_workspace") fail(path, "workspace adapter fixture pointers do not match the contract");
      } else if (entry.profile === "activity") {
        if (entry.schema !== "activity.schema.json" || entry.input !== "/canonical" || entry.expected !== "/expected_activity") fail(path, "activity adapter fixture pointers do not match the contract");
      } else {
        fail(`${path}.profile`, "adapter profile must be workspace or activity");
      }
      if (Object.hasOwn(entry, "query")) fail(`${path}.query`, "adapter fixtures do not have a query");
    } else {
      fail(`${path}.kind`, "fixture kind must be projection or adapter");
    }
  });
  return manifest;
}

function resolveFixturePointer(fixture, pointer, label) {
  if (typeof pointer !== "string" || !pointer.startsWith("/")) fail(label, "expected an absolute fixture pointer");
  let current = fixture;
  for (const rawPart of pointer.slice(1).split("/")) {
    const part = rawPart.replace(/~1/g, "/").replace(/~0/g, "~");
    if ((isObject(current) || Array.isArray(current)) && Object.hasOwn(current, part)) current = current[part];
    else fail(label, `fixture pointer '${pointer}' does not resolve`);
  }
  return current;
}

function fixedTime(fixture, atMs, path) {
  const labels = fixture.time_labels;
  if (!isObject(labels) || !Object.hasOwn(labels, String(atMs))) {
    fail(propertyPath(path, "time_labels"), `missing fixed time label for ${atMs}`);
  }
  return labels[String(atMs)].time;
}

function checkWorkspaceEventIdentity(event, sourceBoot, path) {
  if (typeof event.source_boot !== "string" || event.source_boot.length === 0 || event.source_boot !== sourceBoot) {
    fail(propertyPath(path, "source_boot"), "event source_boot must be non-empty and match the fixture");
  }
  if (!Number.isInteger(event.id) || event.id < 0) fail(propertyPath(path, "id"), "device event id must be a non-negative integer");
  const expectedKey = `${event.source_boot}:${event.id}`;
  if (event.key !== expectedKey) fail(propertyPath(path, "key"), `expected '${expectedKey}'`);
}

function checkProjection(fixture, sourceBoot) {
  assertOnlyKeys(fixture, new Set(["schema_version", "profile", "source_boot", "facts", "query", "time_labels", "expected"]), "$");
  const { facts, query, expected } = fixture;
  if (facts.source_boot !== sourceBoot) fail("$.facts.source_boot", "facts source_boot must match the fixture");
  if (expected.schema_version !== 1) fail("$.expected.schema_version", "expected schema version 1");
  if (expected.audit_unreadable !== (facts.audit === null)) fail("$.expected.audit_unreadable", "must agree with facts.audit");
  if (facts.audit === null) {
    if (expected.events.length !== 0) fail("$.expected.events", "unreadable audit must produce no events");
    if (expected.counts.calls !== 0 || expected.counts.failures !== 0 || expected.counts.refusals !== 0) {
      fail("$.expected.counts", "unreadable audit must have zero calls, failures, and refusals");
    }
  }
  if (!Number.isInteger(query.limit) || query.limit < 0 || query.limit > 50) fail("$.query.limit", "limit must be between 0 and 50");
  if (expected.events.length > query.limit) fail("$.expected.events", `returned events exceed query limit ${query.limit}`);
  const requested = query.requested_session;
  if (expected.missing_session) {
    if (requested !== null && expected.sessions.some((session) => session.id === requested)) {
      fail("$.expected.sessions", "missing Session must be absent from the Session list");
    }
    if (expected.counts.calls !== 0 || expected.counts.failures !== 0 || expected.counts.refusals !== 0) {
      fail("$.expected.counts", "missing Session must have zero calls, failures, and refusals");
    }
  }

  const keys = new Set();
  expected.events.forEach((event, index) => {
    const path = `$.expected.events[${index}]`;
    checkWorkspaceEventIdentity(event, sourceBoot, path);
    if (keys.has(event.key)) fail(propertyPath(path, "key"), `duplicate event key '${event.key}'`);
    keys.add(event.key);
    if (!groups.includes(event.group)) fail(propertyPath(path, "group"), "unknown resource group");
    if (!statuses.includes(event.status)) fail(propertyPath(path, "status"), "unknown call status");
    if (event.time !== fixedTime(fixture, event.at_ms, path)) fail(propertyPath(path, "time"), "does not match its fixed time label");
  });

  const { calls, failures, refusals } = expected.counts;
  if (calls < expected.events.length) fail("$.expected.counts.calls", "cannot be less than returned events");
  if (failures > calls) fail("$.expected.counts.failures", "failures cannot exceed calls");
  if (refusals > calls) fail("$.expected.counts.refusals", "refusals cannot exceed calls");
  const returnedFailures = expected.events.filter((event) => event.status === "failed").length;
  const returnedRefusals = expected.events.filter((event) => event.status === "refused").length;
  if (failures < returnedFailures) fail("$.expected.counts.failures", "must include every returned failed event");
  if (refusals < returnedRefusals) fail("$.expected.counts.refusals", "must include every returned refused event");
  if (failures + refusals > calls) fail("$.expected.counts", "failures plus refusals cannot exceed calls");

  if (!expected.truncated && calls > expected.events.length) fail("$.expected.truncated", "whole-window calls exceed the returned page, so output must be truncated");
  if (facts.audit_truncated && !expected.truncated) fail("$.expected.truncated", "an audit cut must mark output truncated");
  if (expected.truncated && !facts.audit_truncated) {
    if (facts.audit === null || expected.events.length !== query.limit || calls <= expected.events.length) {
      fail("$.expected.truncated", "without an audit cut, truncation must agree with a capped result");
    }
  }

  if (requested === "machine") {
    if (expected.selected_session !== null || !expected.machine_work || expected.missing_session) fail("$.expected", "Machine selection invariants do not match the query");
  } else if (requested !== null) {
    if (expected.machine_work) fail("$.expected.machine_work", "an explicit Session selection cannot be Machine work");
    if (expected.missing_session) {
      if (expected.selected_session !== null || expected.events.length !== 0) fail("$.expected", "a missing Session must select nothing and return no events");
    } else if (expected.selected_session !== requested) {
      fail("$.expected.selected_session", "selection must equal the requested Session");
    }
  } else if (expected.missing_session || expected.machine_work !== (expected.selected_session === null)) {
    fail("$.expected", "automatic selection has inconsistent Machine/missing-Session flags");
  }
  expected.events.forEach((event, index) => {
    const path = `$.expected.events[${index}]`;
    if (expected.machine_work && event.session !== null) fail(propertyPath(path, "session"), "Machine work must not claim a Session");
    if (expected.selected_session !== null && event.session !== expected.selected_session) fail(propertyPath(path, "session"), "event Session must match the selection");
  });
  if (expected.selected_session !== null && !expected.sessions.some((session) => session.id === expected.selected_session)) {
    fail("$.expected.selected_session", "selected Session is absent from the Session list");
  }
  const sessionIds = expected.sessions.map((session) => session.id);
  if (new Set(sessionIds).size !== sessionIds.length) fail("$.expected.sessions", "duplicate Session id");
}

function workspaceAdapterOutput(record, time) {
  const event = record.event;
  return {
    id: event.call_id,
    at_ms: event.at_ms,
    time,
    tool: event.tool,
    group: event.group,
    summary: event.summary,
    status: event.status,
    session: event.session,
    txn: event.txn,
    args: record.args,
    outcome: record.outcome,
    source_boot: event.source_boot,
    key: event.key,
  };
}

function activityAdapterOutput(record, time) {
  const event = record.event;
  const running = event.end_seq === null && event.ended_at_ms === null;
  const status = running ? "running" : event.status === "ok" ? "ok" : "failed";
  const session = event.tool.startsWith("terminal.") && record.args.startsWith("session=")
    ? record.args.slice("session=".length)
    : "";
  return {
    id: event.call_id,
    seq: event.source_seq,
    end_seq: event.end_seq,
    at_ms: event.at_ms,
    time,
    started: record.started,
    duration_ms: record.duration_ms,
    running,
    tool: event.tool,
    verb: toolVerbs.get(event.tool) ?? "",
    group: event.group === "browser" ? "other" : event.group,
    decision: record.decision ?? "",
    status,
    failed: status === "failed",
    caller: record.transport ?? "",
    args: record.args,
    outcome: record.outcome,
    error: record.error_kind ?? "",
    run_id: record.run_id ?? "",
    session,
    turn: false,
    turn_label: "",
  };
}

function checkAdapter(fixture, entry, sourceBoot) {
  const allowed = new Set(["schema_version", "profile", "source_boot", "canonical", "time_labels", entry.expected.slice(1)]);
  assertOnlyKeys(fixture, allowed, "$");
  const record = fixture.canonical;
  const event = record.event;
  if (event.source_boot !== sourceBoot || sourceBoot.length === 0) fail("$.canonical.event.source_boot", "must be non-empty and match the fixture");
  if (!Number.isInteger(event.call_id) || event.call_id < 0) fail("$.canonical.event.call_id", "device adapter requires a numeric call id");
  const expectedKey = `${sourceBoot}:${event.call_id}`;
  if (event.key !== expectedKey) fail("$.canonical.event.key", `expected '${expectedKey}'`);
  const time = fixedTime(fixture, event.at_ms, "$.canonical.event");
  const actual = resolveFixturePointer(fixture, entry.expected, `$.${entry.expected}`);
  const expected = entry.profile === "workspace"
    ? workspaceAdapterOutput(record, time)
    : activityAdapterOutput(record, time);
  if (!isDeepStrictEqual(actual, expected)) {
    fail(`$.${entry.expected}`, "adapter output does not match the canonical record and fixed time label");
  }
}

function validateFixture(fixture, entry, schemas) {
  const schema = schemas instanceof Map ? schemas.get(entry.schema) : schemas[entry.schema];
  if (!schema) fail(`fixture '${entry.file}'`, `schema '${entry.schema}' was not loaded`);
  validateSchema(fixture, schema);
  if (typeof fixture.source_boot !== "string" || fixture.source_boot.length === 0) fail("$.source_boot", "must be a non-empty string");
  if (entry.kind === "projection") {
    requireKeys(fixture, ["facts", "query", "expected"], "$");
    checkProjection(fixture, fixture.source_boot);
  } else if (entry.kind === "adapter") {
    requireKeys(fixture, ["canonical", entry.expected.slice(1)], "$");
    checkAdapter(fixture, entry, fixture.source_boot);
  } else fail(`fixture '${entry.file}'`, "unsupported fixture kind");
  return true;
}

function checkFixtures({ contractDir = defaultContractDir } = {}) {
  const fixturesDir = join(contractDir, "fixtures");
  const manifest = parseJson(readFileSync(join(fixturesDir, "manifest.json"), "utf8"), "manifest.json");
  const diskFiles = readdirSync(fixturesDir)
    .filter((name) => name.endsWith(".json") && name !== "manifest.json")
    .sort();
  validateManifest(manifest, diskFiles);

  const schemas = new Map();
  for (const entry of manifest.fixtures) {
    if (!schemas.has(entry.schema)) {
      schemas.set(entry.schema, parseJson(readFileSync(join(contractDir, entry.schema), "utf8"), entry.schema));
    }
    const fixture = parseJson(readFileSync(join(fixturesDir, entry.file), "utf8"), entry.file);
    try {
      validateFixture(fixture, entry, schemas);
    } catch (error) {
      if (error instanceof ContractError) throw new ContractError(`${entry.file}: ${error.message}`);
      throw error;
    }
  }
  return { fixtures: manifest.fixtures.length };
}

function maskRange(text, start, end) {
  return text.slice(0, start) + text.slice(start, end).replace(/[^\r\n]/g, " ") + text.slice(end);
}

function stripRustCommentsAndLiterals(source) {
  let code = source;
  let index = 0;
  while (index < code.length) {
    if (code.startsWith("//", index)) {
      const end = code.indexOf("\n", index + 2);
      const stop = end === -1 ? code.length : end;
      code = maskRange(code, index, stop);
      index = stop;
      continue;
    }
    if (code.startsWith("/*", index)) {
      const start = index;
      let depth = 1;
      index += 2;
      while (index < code.length && depth > 0) {
        if (code.startsWith("/*", index)) { depth += 1; index += 2; }
        else if (code.startsWith("*/", index)) { depth -= 1; index += 2; }
        else index += 1;
      }
      code = maskRange(code, start, index);
      continue;
    }
    const raw = /^(?:b)?r(#{0,255})"/.exec(code.slice(index));
    if (raw && (index === 0 || !/[A-Za-z0-9_]/.test(code[index - 1]))) {
      const start = index;
      const terminator = `"${raw[1]}`;
      index += raw[0].length;
      const close = code.indexOf(terminator, index);
      index = close === -1 ? code.length : close + terminator.length;
      code = maskRange(code, start, index);
      continue;
    }
    if (code[index] === '"') {
      const start = index;
      index += 1;
      while (index < code.length) {
        if (code[index] === "\\") index += 2;
        else if (code[index] === '"') { index += 1; break; }
        else index += 1;
      }
      code = maskRange(code, start, index);
      continue;
    }
    const character = /^'(?:\\.|[^'\\])'/.exec(code.slice(index));
    if (character) {
      code = maskRange(code, index, index + character[0].length);
      index += character[0].length;
      continue;
    }
    index += 1;
  }
  return code;
}

function stripCfgTestModules(code) {
  const attribute = /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+[A-Za-z_]\w*\s*\{/g;
  let match;
  while ((match = attribute.exec(code)) !== null) {
    const open = match.index + match[0].lastIndexOf("{");
    let depth = 1;
    let index = open + 1;
    while (index < code.length && depth > 0) {
      if (code[index] === "{") depth += 1;
      else if (code[index] === "}") depth -= 1;
      index += 1;
    }
    if (depth !== 0) fail("source", "unclosed #[cfg(test)] module");
    code = maskRange(code, match.index, index);
    attribute.lastIndex = index;
  }
  return code;
}

function splitTopLevel(text) {
  const parts = [];
  let start = 0;
  let braces = 0;
  let parentheses = 0;
  let brackets = 0;
  for (let index = 0; index < text.length; index += 1) {
    const character = text[index];
    if (character === "{") braces += 1;
    else if (character === "}") braces -= 1;
    else if (character === "(") parentheses += 1;
    else if (character === ")") parentheses -= 1;
    else if (character === "[") brackets += 1;
    else if (character === "]") brackets -= 1;
    else if (character === "," && braces === 0 && parentheses === 0 && brackets === 0) {
      parts.push(text.slice(start, index));
      start = index + 1;
    }
  }
  parts.push(text.slice(start));
  return parts;
}

function checkImports(source, { fileName = "activity_contract.rs" } = {}) {
  let code = stripCfgTestModules(stripRustCommentsAndLiterals(source));
  code = code.replace(/\s*::\s*/g, "::");
  function deny(message) {
    fail(fileName, `denied: ${message}`);
  }
  const declarations = new Set();
  const importedNames = new Set();
  for (const match of code.matchAll(/\b(?:struct|enum|trait|type|mod|fn|const|static)\s+([A-Za-z_]\w*)/g)) {
    declarations.add(match[1]);
  }

  function checkPath(path) {
    const parts = path.split("::").filter(Boolean);
    const root = parts[0];
    if (root === "crate" || root === "super") deny(`parent/crate path '${path}' is forbidden`);
    if (root === "self" || safePathRoots.has(root) || declarations.has(root) || importedNames.has(root)) return;
    if (root === "std") {
      if (!allowedStdModules.has(parts[1])) deny(`std module '${parts[1] ?? "(root)"}' is not allowlisted`);
      return;
    }
    if (root === "serde" || root === "serde_json") return;
    deny(`external path root '${root}' is not allowlisted`);
  }

  function parseUseTree(tree, prefix, path) {
    const value = tree.trim();
    if (!value) fail(path, "empty use tree");
    const open = value.indexOf("{");
    if (open !== -1) {
      if (!value.endsWith("}")) fail(path, "malformed use tree");
      const base = value.slice(0, open).trim().replace(/::$/, "").replace(/^::/, "");
      const full = prefix ? `${prefix}::${base}` : base;
      const groupedStdRoot = prefix === "" && base === "std";
      if (!groupedStdRoot) checkPath(full);
      for (const child of splitTopLevel(value.slice(open + 1, -1))) parseUseTree(child, full, path);
      return;
    }
    const aliasParts = value.split(/\s+as\s+/);
    const withoutAlias = aliasParts[0].trim().replace(/^::/, "");
    const full = withoutAlias === "self" && prefix ? prefix : prefix ? `${prefix}::${withoutAlias}` : withoutAlias;
    checkPath(full);
    const importedName = aliasParts.length > 1 ? aliasParts[1].trim() : full.split("::").at(-1);
    const importedRoot = full.split("::")[0];
    const untrustedAlias = aliasParts.length > 1 && ["std", "serde", "serde_json"].includes(importedRoot);
    if (importedName && importedName !== "*" && !untrustedAlias) importedNames.add(importedName);
  }

  const uses = [...code.matchAll(/\buse\s+([^;]*);/g)];
  for (const match of uses) parseUseTree(match[1], "", `${fileName}:use`);

  for (const identifier of forbiddenIdentifiers) {
    if (new RegExp(`\\b${identifier}\\b`).test(code)) deny(`forbidden identifier '${identifier}'`);
  }
  if (readerWriterIdentifiers.test(code) || readerWriterMethods.test(code)) deny("reader/writer I/O helpers are forbidden");
  if (sourceInclusionMacros.test(code)) deny("source/file inclusion macros are forbidden");
  if (pathAttributes.test(code)) deny("#[path] attributes are forbidden");
  if (environmentMacros.test(code) || /\b(?:getenv|setenv|localtime|gmtime|tzset)\b/.test(code)) deny("environment/timezone access is forbidden");

  for (const match of uses) code = maskRange(code, match.index, match.index + match[0].length);
  for (const match of code.matchAll(/\b([A-Za-z_]\w*)::/g)) checkPath(match[1]);
  return { file: fileName, imports: uses.length };
}

function rustToolVerbMap(source) {
  const start = source.indexOf("fn tool_verb(");
  if (start === -1) fail("activity_contract.rs", "tool_verb function is missing");
  const open = source.indexOf("{", start);
  let depth = 0;
  let end = -1;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    else if (source[index] === "}") {
      depth -= 1;
      if (depth === 0) {
        end = index;
        break;
      }
    }
  }
  if (end === -1) fail("activity_contract.rs", "unclosed tool_verb function");
  const verbs = new Map();
  const body = source.slice(open, end + 1);
  const arm = /((?:"[^"]+"\s*\|\s*)*"[^"]+")\s*=>\s*"([^"]*)"/g;
  for (const match of body.matchAll(arm)) {
    for (const name of match[1].matchAll(/"([^"]+)"/g)) verbs.set(name[1], match[2]);
  }
  return verbs;
}

function checkToolVerbParity(source) {
  const rust = rustToolVerbMap(source);
  for (const [tool, expected] of requiredToolVerbs) {
    if (toolVerbs.get(tool) !== expected) {
      fail("check-activity-contract.mjs", `toolVerbs '${tool}' must be '${expected}'`);
    }
    if (rust.get(tool) !== expected) {
      fail("activity_contract.rs", `tool_verb '${tool}' must be '${expected}'`);
    }
  }
  return { verbs: requiredToolVerbs.size };
}

function main() {
  try {
    const source = readFileSync(defaultSourceFile, "utf8");
    const fixtures = checkFixtures();
    checkImports(source, { fileName: "activity_contract.rs" });
    const parity = checkToolVerbParity(readContractTree());
    console.log(`activity contract: ${fixtures.fixtures} fixtures, ${parity.verbs} tool verbs, and production imports passed`);
  } catch (error) {
    console.error(`activity contract: ${error.message}`);
    process.exitCode = 1;
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) main();

export {
  ContractError,
  checkFixtures,
  checkImports,
  checkToolVerbParity,
  validateFixture,
  validateManifest,
  validateSchema,
};
