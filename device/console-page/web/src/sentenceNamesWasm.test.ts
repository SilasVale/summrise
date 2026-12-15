// Dual-run equivalence for `sentenceNamesKind`'s lowercasing.
//
// The oracle is the pre-migration TypeScript, copied verbatim from
// DevicePageShell.tsx at 718fe1a2:
//
//   return sentence.toLowerCase().includes(kind.toLowerCase());
//
// The candidate is the wasm mirror in device/console-logic
// (`sentence.to_lowercase().contains(&kind.to_lowercase())`), which runs Unicode
// lowercase on Rust chars instead of JS UTF-16 code units. The table pins the
// non-ASCII cases where the two standards could part ways (Greek final sigma and
// its context, İ, ẞ, ǅ, Deseret, Kelvin sign, Cherokee, ï), and the sweep covers
// the Greek final-sigma context across the BMP, where JS's context-sensitive
// lowercase and Rust's could disagree on any single code point.
import { describe, expect, it } from "vitest";
import { sentenceNamesKind } from "./logic";

// ── Oracle: the pre-migration pure logic, verbatim ─────────────────────────────────────────

function oracleSentenceNamesKind(sentence: string, kind: string): boolean {
  return sentence.toLowerCase().includes(kind.toLowerCase());
}

// ── The table ──────────────────────────────────────────────────────────────────────────────

const table: Array<[sentence: string, kind: string]> = [
  ["SESSION.IDLE on 工坊", "session"],
  ["Session.Idle on 工坊", "SESSION"],
  ["terminal 2 opened on 工坊", "session"],
  ["ας έγινε η σύνδεση", "Σ"],
  ["ΑΣ", "ς"],
  ["ΑΣ Α", "Σ"],
  ["ΣΣ", "σς"],
  ["İstanbul", "i̇"],
  ["istanbul", "İ"],
  ["ẞ ready", "ß"],
  ["ǅungla", "ǆ"],
  ["𐐀 DESERET", "𐐨"],
  ["KELVIN K", "k"],
  ["ᏣᎳᎩ", "ꮳ"],
  ["ΐ", "ΐ"],
  ["straße", "STRASSE"],
  ["日本語の文", "日本"],
  ["", ""],
  ["anything", ""]
];

describe("sentenceNamesKind wasm dual-run", () => {
  for (const [sentence, kind] of table) {
    it(`lowercases ${JSON.stringify(sentence)} / ${JSON.stringify(kind)} like JS`, () => {
      expect(sentenceNamesKind(sentence, kind)).toBe(oracleSentenceNamesKind(sentence, kind));
    });
  }

  it("agrees with JS over the Greek final-sigma context in the BMP", () => {
    const mismatches: string[] = [];
    for (let codePoint = 0x20; codePoint <= 0x2fff; codePoint += 1) {
      if (codePoint >= 0xd800 && codePoint <= 0xdfff) continue;
      const character = String.fromCodePoint(codePoint);
      const pairs: Array<[string, string]> = [
        [`Α${character}`, `Σ${character}`],
        [`${character}Σ`, `${character}ς`]
      ];
      for (const [sentence, kind] of pairs) {
        if (sentenceNamesKind(sentence, kind) !== oracleSentenceNamesKind(sentence, kind)) {
          mismatches.push(`${JSON.stringify(sentence)} / ${JSON.stringify(kind)}`);
        }
      }
    }
    expect(mismatches).toEqual([]);
  });
});
