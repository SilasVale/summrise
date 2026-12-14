import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  checkRunLimits,
  loadContract,
  resolveSentences,
} from "./check-run-limits.mjs";

const repoRoot = fileURLToPath(new URL("../", import.meta.url));
const REL = {
  contract: "device/run-limits/v1.json",
  rust: "device/core/src/capabilities/runs.rs",
  ts: "device/console-page/web/src/runHonesty.ts",
  dedupe: "device/device/src/runs_dedupe.rs",
  pending: "device/device/src/runs_pending.rs",
  exit: "device/device/src/runs_exit.rs",
};
// The fallback variants, used only in temp roots that have no sentinel files.
const baseSelection = {
  dedupe: "bootScoped64",
  exit: "detached",
  worker: "threadFallback",
};
// At this execution base all three sentinel files exist, so the live root
// resolves the advanced variants (the plan's P:130 line is stale for this base).
const advancedSelection = {
  dedupe: "durable512",
  exit: "supervisor",
  worker: "typedRefusal",
};

function readJson(root, relative) {
  return JSON.parse(readFileSync(join(root, relative), "utf8"));
}

function readText(root, relative) {
  return readFileSync(join(root, relative), "utf8");
}

function writeJson(root, relative, value) {
  writeFileSync(join(root, relative), `${JSON.stringify(value, null, 2)}\n`);
}

// Copied-fixture pattern (check-activity-contract.test.mjs:49-57): every
// mutation happens in a private temp root; the authoritative fixture and the
// two production surfaces are never written to.
function withCopiedContract(run) {
  const root = mkdtempSync(join(tmpdir(), "run-limits-"));
  try {
    for (const [relative, source] of [
      [REL.contract, join(repoRoot, REL.contract)],
      [REL.rust, join(repoRoot, REL.rust)],
      [REL.ts, join(repoRoot, REL.ts)],
    ]) {
      const target = join(root, relative);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, readFileSync(source, "utf8"));
    }
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

// Seed the resolved literals into the copied surfaces so parity holds; a single
// targeted mutation then proves the gate refuses divergence on either surface.
function seedSentences(root, sentences) {
  for (const relative of [REL.rust, REL.ts]) {
    const target = join(root, relative);
    const current = readText(root, relative);
    // Only seed literals the copied surface lacks, so a lane that has already
    // landed its sentences cannot create duplicate occurrences.
    const missing = Object.values(sentences).filter((value) => !current.includes(value));
    if (missing.length === 0) continue;
    const block = [
      "// parity probe (test-only copy)",
      ...missing.map((value) => `// ${value}`),
      "",
    ].join("\n");
    writeFileSync(target, `${current}\n${block}`);
  }
}

function mutateSentenceIn(root, relative, original, mutation) {
  const target = join(root, relative);
  const before = readText(root, relative);
  assert.ok(before.includes(original), `${relative} must contain the seeded literal`);
  // Replace every occurrence: a landed production copy plus a seeded copy must
  // both diverge, otherwise an untouched copy would keep parity green.
  writeFileSync(target, before.split(original).join(mutation));
}

function expectedSentences(root) {
  const contract = readJson(root, REL.contract);
  const selection = resolveSentences({ root }).selection;
  return {
    accepted: contract.stable.accepted,
    unknown: contract.stable.unknown,
    replayed: contract.stable.replayed,
    finalRecord: contract.stable.finalRecord,
    dedupe: contract.variants.dedupe[selection.dedupe],
    exit: contract.variants.exit[selection.exit],
    worker: contract.variants.worker[selection.worker],
  };
}

test("the_selected_variant_matches_the_files_on_disk", () => {
  const live = resolveSentences({ root: repoRoot });
  const fixture = loadContract({ root: repoRoot });
  assert.deepEqual(live.selection, advancedSelection);
  assert.equal(live.dedupe, fixture.variants.dedupe.durable512);
  assert.equal(live.exit, fixture.variants.exit.supervisor);
  assert.equal(live.worker, fixture.variants.worker.typedRefusal);

  withCopiedContract((root) => {
    // A copied root has no sentinel files, so the fallback variants resolve.
    assert.deepEqual(resolveSentences({ root }).selection, baseSelection);
    for (const relative of [REL.dedupe, REL.pending, REL.exit]) {
      const target = join(root, relative);
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, "// test-only sentinel\n");
    }
    const advanced = resolveSentences({ root });
    assert.deepEqual(advanced.selection, advancedSelection);
    const copied = loadContract({ root });
    assert.equal(advanced.dedupe, copied.variants.dedupe.durable512);
    assert.equal(advanced.exit, copied.variants.exit.supervisor);
    assert.equal(advanced.worker, copied.variants.worker.typedRefusal);

    // An explicit selection that disagrees with the files on disk is refused.
    assert.throws(
      () => checkRunLimits({ root, selection: { ...baseSelection } }),
      /selection/i,
    );
  });
});

test("no_sentence_echoes_a_secret_path_or_command", () => {
  withCopiedContract((root) => {
    assert.deepEqual(checkRunLimits({ root }).leaks, []);
  });

  const forbiddenShapes = [
    "/home/zss/.dsh",
    "/tmp/probe",
    "C:\\ProgramData",
    "Bearer abc",
    "srm_abc",
    "token=abc",
    "secret=abc",
    "rm -rf probe",
    "sudo probe",
    "$(id)",
    "`id`",
  ];
  for (const shape of forbiddenShapes) {
    withCopiedContract((root) => {
      const contract = readJson(root, REL.contract);
      contract.stable.accepted = `The device accepted this run. ${shape}`;
      writeJson(root, REL.contract, contract);
      assert.throws(
        () => checkRunLimits({ root }),
        /v1\.json|stable\.accepted|forbidden/i,
      );
    });
  }

  for (const word of ["succeeded", "exit 0", "completed", "sandbox"]) {
    withCopiedContract((root) => {
      const contract = readJson(root, REL.contract);
      contract.stable.accepted = `This run ${word}.`;
      writeJson(root, REL.contract, contract);
      assert.throws(
        () => checkRunLimits({ root }),
        /v1\.json|stable\.accepted|forbidden/i,
      );
    });
  }

  withCopiedContract((root) => {
    const contract = readJson(root, REL.contract);
    contract.variants.exit.supervisor = "These writes are undone.";
    writeJson(root, REL.contract, contract);
    assert.throws(() => checkRunLimits({ root }), /undone|forbidden|v1\.json/i);
  });
});

test("a_mutated_rust_sentence_is_refused", () => {
  withCopiedContract((root) => {
    const sentences = expectedSentences(root);
    seedSentences(root, sentences);
    assert.equal(checkRunLimits({ root, requireParity: true }).rustOk, true);
    mutateSentenceIn(
      root,
      REL.rust,
      sentences.accepted,
      sentences.accepted.replace("memory for this boot only", "on durable disk"),
    );
    assert.throws(
      () => checkRunLimits({ root, requireParity: true }),
      /runs\.rs/i,
    );
  });
});

test("a_mutated_typescript_sentence_is_refused", () => {
  withCopiedContract((root) => {
    const sentences = expectedSentences(root);
    seedSentences(root, sentences);
    assert.equal(checkRunLimits({ root, requireParity: true }).tsOk, true);
    mutateSentenceIn(
      root,
      REL.ts,
      sentences.finalRecord,
      sentences.finalRecord.replace("runs.get", "runs.list"),
    );
    assert.throws(
      () => checkRunLimits({ root, requireParity: true }),
      /runHonesty\.ts/i,
    );
  });
});

test("an_empty_or_extra_key_is_refused", () => {
  const cases = [
    {
      name: "empty stable literal",
      mutate: (contract) => {
        contract.stable.accepted = "";
      },
      pattern: /accepted|empty|stable/i,
    },
    {
      name: "extra top-level key",
      mutate: (contract) => {
        contract.unexpected = "x";
      },
      pattern: /unexpected|key/i,
    },
    {
      name: "extra stable key",
      mutate: (contract) => {
        contract.stable.extra = "x";
      },
      pattern: /extra|stable/i,
    },
    {
      name: "extra variant key",
      mutate: (contract) => {
        contract.variants.exit.extra = "x";
      },
      pattern: /extra|exit/i,
    },
    {
      name: "missing stable key",
      mutate: (contract) => {
        delete contract.stable.finalRecord;
      },
      pattern: /finalRecord|stable|key/i,
    },
    {
      name: "wrong schema version",
      mutate: (contract) => {
        contract.schema = 2;
      },
      pattern: /schema/i,
    },
    {
      name: "interpolated literal",
      mutate: (contract) => {
        contract.stable.unknown = "Result %s for {}";
      },
      pattern: /interpol|%s|\{\}/i,
    },
    {
      name: "multiline literal",
      mutate: (contract) => {
        contract.stable.replayed = "one line\ntwo lines";
      },
      pattern: /one-line|line/i,
    },
  ];
  for (const { mutate, pattern } of cases) {
    withCopiedContract((root) => {
      const contract = readJson(root, REL.contract);
      mutate(contract);
      writeJson(root, REL.contract, contract);
      assert.throws(() => checkRunLimits({ root }), pattern);
    });
  }
});

test("check_run_limits_reports_the_resolved_sentences", () => {
  withCopiedContract((root) => {
    const sentences = expectedSentences(root);
    seedSentences(root, sentences);
    const result = checkRunLimits({ root, requireParity: true });
    assert.deepEqual(result.sentences, sentences);
    assert.equal(Object.keys(result.sentences).length, 7);
    assert.equal(result.rustOk, true);
    assert.equal(result.tsOk, true);
    assert.deepEqual(result.leaks, []);
    assert.deepEqual(result.selection, baseSelection);
  });
});
