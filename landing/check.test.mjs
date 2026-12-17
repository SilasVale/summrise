import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const landingDir = fileURLToPath(new URL(".", import.meta.url));

function withLandingCopy(mutate, run) {
  const directory = mkdtempSync(join(tmpdir(), "landing-check-"));
  try {
    cpSync(landingDir, directory, {
      recursive: true,
      filter: (src) => !src.includes(`${join(landingDir, "shots")}`),
    });
    const index = join(directory, "public", "index.html");
    const original = readFileSync(index, "utf8");
    writeFileSync(index, mutate ? original.replace("</body>", `${mutate}</body>`) : original);
    run(join(directory, "check.mjs"));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function runCheck(checkPath) {
  return spawnSync(process.execPath, [checkPath], { encoding: "utf8" });
}

test("the unmodified page passes", () => {
  withLandingCopy(null, (checkPath) => {
    const result = runCheck(checkPath);
    assert.equal(result.status, 0, result.stderr);
  });
});

test("placeholder words are rejected in any letter case", () => {
  const cases = [
    ["TODO", "<!-- TODO -->"],
    ["TODO", "<!-- Todo: -->"],
    ["TODO", "<!-- todo: -->"],
    ["TODO", "<!-- ToDo -->"],
    ["FIXME", "<!-- Fixme -->"],
    ["Lorem ipsum", "<!-- lorem IPSUM -->"],
    ["PLACEHOLDER", "<!-- PlaceHolder -->"],
    ["xxx", "<!-- XXX -->"],
    ["<version>", "<!-- <VERSION> -->"],
  ];
  for (const [bad, needle] of cases) {
    withLandingCopy(needle, (checkPath) => {
      const result = runCheck(checkPath);
      assert.notEqual(result.status, 0, needle);
      assert.ok(
        result.stderr.includes(`placeholder text in the page: ${bad}`),
        `${needle}: ${result.stderr}`,
      );
    });
  }
});

test("a retired console link is rejected", () => {
  withLandingCopy('<a href="https://console.saisi.online">Open the console</a>', (checkPath) => {
    const result = runCheck(checkPath);
    assert.notEqual(result.status, 0);
    assert.ok(
      result.stderr.includes("retired console reference in the page: console.saisi.online"),
      result.stderr,
    );
  });
});

test("a dark brand tile is rejected", () => {
  withLandingCopy(
    '<svg viewBox="0 0 48 48"><rect x="1" y="1" width="46" height="46" rx="10" fill="#121214" stroke="#FFFFFF" stroke-width="2"/></svg>',
    (checkPath) => {
      const result = runCheck(checkPath);
      assert.notEqual(result.status, 0);
      assert.ok(result.stderr.includes("dark brand tile in the page"), result.stderr);
    },
  );
});
