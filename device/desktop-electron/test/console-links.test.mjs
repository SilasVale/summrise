// SESSION DEEP LINKS AS PURE DATA AND DECISIONS (G8-B).
//
// The target is the MAIN window; P0 has no console window, so `src/console-links.ts` carries no
// console-window branches or identifiers. This suite pins the four Rust fragments character for
// character, the JSON-literal hash script, the hash-vs-load decision table, and the module's purity
// (no Electron import, no console-window code path).
import test from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const { SESSION_FRAGMENTS, sessionFragment, hashScript, deepLinkTarget } = require("../src/console-links.js");
const ROOT = new URL("../", import.meta.url);
const read = (p) => readFileSync(new URL(p, ROOT), "utf8");

test("the four session rows are the Rust shell's four fragments, character for character", () => {
  assert.deepEqual(SESSION_FRAGMENTS, {
    "new-pty": "#device/terminal/new=local",
    "new-ssh": "#device/terminal/new=ssh",
    "new-serial": "#device/terminal/new=serial",
    "new-browser": "#device/browser/open=about%3Ablank",
  });
  for (const [action, fragment] of Object.entries(SESSION_FRAGMENTS)) {
    assert.equal(sessionFragment(action), fragment, `${action} delivers ${fragment}`);
  }
  assert.equal(JSON.stringify(SESSION_FRAGMENTS), JSON.stringify({
    "new-pty": "#device/terminal/new=local",
    "new-ssh": "#device/terminal/new=ssh",
    "new-serial": "#device/terminal/new=serial",
    "new-browser": "#device/browser/open=about%3Ablank",
  }), "the Rust constants verbatim (the device page's surface-link reader matches them)");
});

test("the hash script is a JSON literal: a quote cannot become script", () => {
  const prefix = "window.location.hash = ";
  // `"`, `\`, `</script>` and a newline all stay inside the JSON string literal.
  for (const fragment of [
    '#x" ; alert(1);//',
    "#device/terminal/new=ssh",
    "#back\\slash",
    "#close</script><script>alert(1)</script>",
    "#line\nbreak",
  ]) {
    const script = hashScript(fragment);
    assert.equal(script, prefix + JSON.stringify(fragment) + ";");
    assert.ok(script.startsWith('window.location.hash = "'), "the right-hand side is one double-quoted literal");
    assert.ok(script.endsWith('";'), "the assignment is terminated inside the literal");
    assert.equal(script.slice('window.location.hash = '.length, -1), JSON.stringify(fragment),
      "everything between the delimiters is JSON.stringify(fragment)");
    assert.equal(JSON.parse(script.slice('window.location.hash = '.length, -1)), fragment,
      "parsing the literal yields the fragment unchanged");
  }
  const hostile = hashScript('#x" ; alert(1);//');
  assert.equal(hostile.match(/"/g).length, 3, "the data's one quote is escaped; only the two delimiters plus the escaped quote appear");
  assert.ok(hostile.includes('\\"'), "a quote in the fragment is escaped");
  assert.ok(hashScript("#back\\slash").includes("\\\\"), "a backslash in the fragment is escaped");
  assert.ok(hashScript("#line\nbreak").includes("\\n"), "a newline in the fragment is escaped");
});

test("a deep link targets the main page's hash on an admitted page and a fresh load otherwise", () => {
  assert.equal(deepLinkTarget({ mainPageAdmitted: true, offline: false }), "hash",
    "an admitted device page receives the fragment through executeJavaScript");
  assert.equal(deepLinkTarget({ mainPageAdmitted: false, offline: true }), "load",
    "the offline page is replaced by the intended entry URL plus the fragment");
  assert.equal(deepLinkTarget({ mainPageAdmitted: false, offline: false }), "load",
    "a foreign or not-yet-loaded main window is loaded at the entry URL plus the fragment");
  assert.equal(deepLinkTarget({ mainPageAdmitted: true, offline: true }), "load",
    "offline wins: a file page is never treated as the admitted page");
});

test("the session link module is pure and there is no console-window code path in src", () => {
  const links = read("src/console-links.ts");
  assert.doesNotMatch(links, /from\s+["']electron["']|require\(\s*["']electron["']\s*\)/, "console-links.ts imports no Electron runtime");
  const sourceFiles = readdirSync(new URL("src/", ROOT), { withFileTypes: true })
    .filter((entry) => entry.isFile() && /\.(ts|js)$/.test(entry.name))
    .map((entry) => entry.name);
  for (const name of sourceFiles) {
    const source = read(`src/${name}`);
    assert.doesNotMatch(source, /console-window|consoleWindow/, `${name} must not carry a console-window path (G8-C is dropped)`);
  }
});
