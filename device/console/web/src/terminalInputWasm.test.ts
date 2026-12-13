// THE ORACLE FOR THE TERMINAL INPUT MIGRATION.
//
// `terminalInput.ts`'s `typedText` now comes from wasm (`terminal_typed_text_json` in
// device/console-logic). This file keeps the pre-migration regex implementation verbatim as
// the oracle and asserts the migrated function answers exactly the same over a matrix —
// including where an incomplete sequence falls back to the generic-escape alternative and
// the bytes after it survive as typed text. `WRITE_BURST_MS` is a plain constant and stays
// in TS; its existing test in `terminalInput.test.ts` still pins it.
import { describe, expect, it } from "vitest";
import { typedText } from "./terminalInput";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const ANSI_ESCAPE =
  /\x1b\[[0-?]*[ -/]*[@-~]|\x1bO[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)?|\x1b[PX^_][^\x1b]*(?:\x1b\\)?|\x1b[ -/]*[@-~]?/g;

function oracleTypedText(input: string): string | null {
  const text = input.replace(ANSI_ESCAPE, "");
  return /[^\x00-\x1f\x7f-\x9f]/.test(text) ? text : null;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const ESC = "\x1b";

const keeps: string[] = [
  "ls -la",
  " ",
  "git commit -m x",
  "héllo",
  "日本語",
  "hi 😀",
  "echo audit37\r",
  "\u00a0",
  `${ESC}[!`,
  `${ESC}[1;`,
  `${ESC}[1;5`,
  `a${ESC}b`,
  `ab${ESC}[Icd${ESC}[O`,
  `${ESC}[200~hello world${ESC}[201~`,
  "x".repeat(5_000),
  `${"x".repeat(5_000)}${ESC}[A${"y".repeat(5_000)}`
];

const nulls: string[] = [
  "",
  "\r",
  "\n",
  "\t",
  "\x7f",
  "\x07",
  ESC,
  "\x9b",
  "\x85",
  "\r\t\x7f\x07",
  `${ESC}[I`,
  `${ESC}[O`,
  `${ESC}[A`,
  `${ESC}[H`,
  `${ESC}[1;5C`,
  `${ESC}OA`,
  `${ESC}[200~`,
  `${ESC}[?25l`,
  `${ESC}]0;my title\x07`,
  `${ESC}]0;my title${ESC}\\`,
  `${ESC}]0;title`,
  `${ESC}]ab${ESC}[A`,
  `${ESC}P1;2|payload${ESC}\\`,
  `${ESC}Pa\x07b${ESC}\\`,
  `${ESC}c`,
  `${ESC}[`,
  `${ESC}[!x`,
  `${ESC} `,
  `${ESC}O`
];

describe("the wasm typed text matches the pre-migration TypeScript", () => {
  it.each(keeps.map((input, index) => [index, input] as const))("keeps case %s", (_index, input) => {
    expect(typedText(input)).toBe(oracleTypedText(input));
    expect(typedText(input)).not.toBeNull();
  });

  it.each(nulls.map((input, index) => [index, input] as const))("drops case %s", (_index, input) => {
    expect(typedText(input)).toBe(oracleTypedText(input));
    expect(typedText(input)).toBeNull();
  });
});
