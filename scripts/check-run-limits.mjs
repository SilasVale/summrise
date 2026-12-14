// Mutation-proofed gate for the one exact-string client limitation contract.
//
// No network, clock or environment access: every decision comes from the
// fixture bytes, the two production surfaces, and filesystem sentinels.
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));
const CONTRACT_REL = "device/run-limits/v1.json";
const RUST_REL = "device/core/src/capabilities/runs.rs";
const TS_REL = "device/console-page/web/src/runHonesty.ts";
const DEDUPE_SENTINEL = "device/device/src/runs_dedupe.rs";
const PENDING_SENTINEL = "device/device/src/runs_pending.rs";
const EXIT_SENTINEL = "device/device/src/runs_exit.rs";

const STABLE_KEYS = ["accepted", "unknown", "replayed", "finalRecord"];
const VARIANT_KEYS = {
  dedupe: ["bootScoped64", "durable512"],
  exit: ["detached", "supervisor"],
  worker: ["threadFallback", "typedRefusal"],
};
const AXES = ["dedupe", "exit", "worker"];
const FORBIDDEN_SHAPES = [
  "/home/",
  "/tmp/",
  "C:\\",
  "Bearer ",
  "srm_",
  "token=",
  "secret=",
  "rm -",
  "sudo ",
  "$(",
  "`",
];
const FORBIDDEN_WORDS = ["succeeded", "exit 0", "completed", "sandbox", "undone"];

class ContractError extends Error {
  constructor(message) {
    super(message);
    this.name = "ContractError";
  }
}

function fail(surface, message) {
  throw new ContractError(`${surface}: ${message}`);
}

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function assertExactKeys(value, expected, surface) {
  if (!isObject(value)) fail(surface, "must be an object");
  const actual = Object.keys(value).sort();
  const wanted = [...expected].sort();
  if (actual.length !== wanted.length || actual.some((key, i) => key !== wanted[i])) {
    fail(
      surface,
      `keys must be exactly ${wanted.join(", ")} (found ${actual.join(", ") || "none"})`,
    );
  }
}

function validateLiteral(value, surface) {
  if (typeof value !== "string") fail(surface, "must be a string literal");
  if (value.length === 0 || value.trim().length === 0) {
    fail(surface, "must be a non-empty one-line literal");
  }
  if (/[\r\n\u2028\u2029]/.test(value)) {
    fail(surface, "must be a non-empty one-line literal");
  }
  if (value.includes("{}") || value.includes("%s") || value.includes("`")) {
    fail(surface, "must be a fixed literal with no {} / %s / backtick interpolation");
  }
  for (const shape of FORBIDDEN_SHAPES) {
    if (value.includes(shape)) {
      fail(surface, `contains forbidden shape ${JSON.stringify(shape)}`);
    }
  }
  // The only permitted "undone" is the explicit denial "not undone".
  const relaxed = value.replace(/not undone/gi, "<allowed-denial>");
  const lowered = relaxed.toLowerCase();
  for (const word of FORBIDDEN_WORDS) {
    if (lowered.includes(word)) {
      fail(surface, `contains forbidden success word ${JSON.stringify(word)}`);
    }
  }
}

function validateContract(contract, surface) {
  if (!isObject(contract)) fail(surface, "fixture must be a JSON object");
  assertExactKeys(contract, ["schema", "stable", "variants", "source"], surface);
  if (contract.schema !== 1) fail(`${surface}.schema`, "must be exactly 1");

  assertExactKeys(contract.stable, STABLE_KEYS, `${surface}.stable`);
  assertExactKeys(contract.variants, AXES, `${surface}.variants`);
  for (const axis of AXES) {
    assertExactKeys(
      contract.variants[axis],
      VARIANT_KEYS[axis],
      `${surface}.variants.${axis}`,
    );
  }
  for (const key of STABLE_KEYS) {
    validateLiteral(contract.stable[key], `${surface}.stable.${key}`);
  }
  for (const axis of AXES) {
    for (const key of VARIANT_KEYS[axis]) {
      validateLiteral(
        contract.variants[axis][key],
        `${surface}.variants.${axis}.${key}`,
      );
    }
  }
  // Provenance is never rendered, but still must be a clean one-line literal.
  validateLiteral(contract.source, `${surface}.source`);
}

function readJson(root, relative, surface) {
  const file = join(root, relative);
  let text;
  try {
    text = readFileSync(file, "utf8");
  } catch (error) {
    fail(surface, `cannot read fixture (${error.code || error.message})`);
  }
  try {
    return JSON.parse(text);
  } catch (error) {
    fail(surface, `invalid JSON (${error.message})`);
  }
}

function readSurface(root, relative) {
  try {
    return readFileSync(join(root, relative), "utf8");
  } catch (error) {
    fail(relative, `cannot read surface (${error.code || error.message})`);
  }
}

function sentinels(root) {
  return {
    dedupe: existsSync(join(root, DEDUPE_SENTINEL)),
    pending: existsSync(join(root, PENDING_SENTINEL)),
    exit: existsSync(join(root, EXIT_SENTINEL)),
  };
}

function describeSelection(selection) {
  return `dedupe=${selection.dedupe} exit=${selection.exit} worker=${selection.worker}`;
}

function loadContract({ root = repoRoot } = {}) {
  const contract = readJson(root, CONTRACT_REL, CONTRACT_REL);
  validateContract(contract, CONTRACT_REL);
  return contract;
}

function resolveSentences({ root = repoRoot, selection } = {}) {
  const contract = loadContract({ root });
  const present = sentinels(root);
  const resolved = {
    dedupe: present.dedupe ? "durable512" : "bootScoped64",
    exit: present.pending ? "supervisor" : "detached",
    worker: present.pending ? "typedRefusal" : "threadFallback",
  };

  if (selection !== undefined) {
    assertExactKeys(selection, AXES, "selection");
    for (const axis of AXES) {
      if (typeof selection[axis] !== "string") {
        fail("selection", `${axis} must be a variant name string`);
      }
    }
    if (
      AXES.some((axis) => selection[axis] !== resolved[axis])
    ) {
      fail(
        "selection",
        `explicit ${describeSelection(selection)} disagrees with files on disk ` +
          `(${describeSelection(resolved)}; runs_dedupe=${present.dedupe} ` +
          `runs_pending=${present.pending} runs_exit=${present.exit})`,
      );
    }
  }

  return {
    accepted: contract.stable.accepted,
    unknown: contract.stable.unknown,
    replayed: contract.stable.replayed,
    finalRecord: contract.stable.finalRecord,
    dedupe: contract.variants.dedupe[resolved.dedupe],
    exit: contract.variants.exit[resolved.exit],
    worker: contract.variants.worker[resolved.worker],
    selection: resolved,
  };
}

/**
 * Validate the contract, resolve the on-disk variants and measure parity.
 *
 * Structural, style, leak and selection failures throw a ContractError that
 * names the diverging surface. Parity is reported as rustOk / tsOk so the CLI
 * can state honestly that the sentences are not yet present on a base before
 * the surfaces are wired; pass requireParity: true to turn a parity divergence
 * into a throwing failure naming the diverging surface.
 */
function checkRunLimits({
  root = repoRoot,
  requireParity = false,
  selection,
} = {}) {
  loadContract({ root });
  const resolved = resolveSentences({ root, selection });
  const { selection: resolvedSelection, ...sentences } = resolved;

  const rust = readSurface(root, RUST_REL);
  const ts = readSurface(root, TS_REL);
  const missingRust = [];
  const missingTs = [];
  for (const [key, sentence] of Object.entries(sentences)) {
    if (!rust.includes(sentence)) missingRust.push(key);
    if (!ts.includes(sentence)) missingTs.push(key);
  }
  const rustOk = missingRust.length === 0;
  const tsOk = missingTs.length === 0;

  if (requireParity && !rustOk) {
    fail(
      RUST_REL,
      `resolved sentence(s) ${missingRust.join(", ")} missing or diverged byte-for-byte`,
    );
  }
  if (requireParity && !tsOk) {
    fail(
      TS_REL,
      `resolved sentence(s) ${missingTs.join(", ")} missing or diverged byte-for-byte`,
    );
  }

  return {
    sentences,
    rustOk,
    tsOk,
    leaks: [],
    selection: resolvedSelection,
  };
}

function main() {
  let summary = null;
  try {
    const resolved = resolveSentences({ root: repoRoot });
    const { selection, ...sentences } = resolved;
    summary =
      `run limits: ${Object.keys(sentences).length} sentences, ` +
      `variants dedupe=${selection.dedupe} exit=${selection.exit} worker=${selection.worker}`;
    console.log(summary);

    const result = checkRunLimits({ root: repoRoot });
    if (result.rustOk && result.tsOk && result.leaks.length === 0) {
      console.log(
        "run limits: fixture, Rust declaration and console copy are byte-for-byte identical",
      );
      return;
    }
    const missingSurfaces = [];
    if (!result.rustOk) missingSurfaces.push(RUST_REL);
    if (!result.tsOk) missingSurfaces.push(TS_REL);
    console.error(
      `run limits: parity not established; resolved sentences are absent or diverged in ` +
        missingSurfaces.join(" and "),
    );
    process.exitCode = 1;
  } catch (error) {
    console.error(`run limits: ${error.message}`);
    process.exitCode = 1;
  }
}

if (
  process.argv[1] &&
  pathToFileURL(resolve(process.argv[1])).href === import.meta.url
) {
  main();
}

export {
  ContractError,
  checkRunLimits,
  loadContract,
  resolveSentences,
};
