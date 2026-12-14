import { describe, expect, it } from "vitest";
import { typedText, WRITE_BURST_MS } from "./terminalInput";

// `typedText` decides what the last-line card and the activity rail may present as input. xterm
// sends focus reports, arrows and function keys through the same `onData` a keystroke uses, so the
// tests below are about the GRAMMAR of what arrives, not about a particular key: a sequence is
// removed whole, and only what remains is judged.

const ESC = "\x1b";

describe("typedText — what a person typed, not what the terminal sent", () => {
  it.each([
    ["plain text", "ls -la", "ls -la"],
    ["a lone space (the space bar is a keystroke)", " ", " "],
    ["text with an inner space", "git commit -m x", "git commit -m x"],
    ["accented text", "héllo", "héllo"],
    ["CJK text", "日本語", "日本語"],
    ["an emoji (a surrogate pair)", "hi 😀", "hi 😀"]
  ])("keeps %s", (_case, input, expected) => {
    expect(typedText(input)).toBe(expected);
  });

  it.each([
    ["an empty write", ""],
    ["Enter", "\r"],
    ["a newline", "\n"],
    ["Tab", "\t"],
    ["Backspace", "\x7f"],
    ["a stray BEL", "\x07"],
    ["a lone escape", ESC],
    ["a C1 control (the 8-bit CSI introducer)", "\x9b"],
    ["only control bytes", "\r\t\x7f\x07"]
  ])("returns null for %s", (_case, input) => {
    expect(typedText(input)).toBeNull();
  });

  it("keeps the text of a command sent with Enter, including the Enter itself", () => {
    // Only ESCAPE SEQUENCES are removed; a CR stays in the text. The card trims what it draws, and
    // pinning this here says a trailing Enter does not make the write input-less.
    expect(typedText("echo audit37\r")).toBe("echo audit37\r");
  });

  it("removes a focus report entirely, including its printable final byte", () => {
    // `ESC[I` ends in `I`, a printable letter: a test for "contains a printable character" that ran
    // before the sequence was removed would call the focus report typing.
    expect(typedText(`${ESC}[I`)).toBeNull();
    expect(typedText(`${ESC}[O`)).toBeNull();
  });

  it("keeps typed text around a focus report and drops the report", () => {
    expect(typedText(`ab${ESC}[Icd${ESC}[O`)).toBe("abcd");
  });

  it.each([
    ["an up arrow (CSI)", `${ESC}[A`],
    ["a home key (CSI)", `${ESC}[H`],
    ["Ctrl+Right (CSI with parameters)", `${ESC}[1;5C`],
    ["an SS3 application-cursor key", `${ESC}OA`],
    ["a bracketed-paste opening marker alone", `${ESC}[200~`],
    ["an OSC title set, BEL-terminated", `${ESC}]0;my title\x07`],
    ["an OSC title set, ST-terminated", `${ESC}]0;my title${ESC}\\`],
    ["a DCS string", `${ESC}P1;2|payload${ESC}\\`]
  ])("removes %s", (_case, input) => {
    expect(typedText(input)).toBeNull();
  });

  it("keeps pasted text and removes the bracketed-paste markers", () => {
    expect(typedText(`${ESC}[200~hello world${ESC}[201~`)).toBe("hello world");
  });

  it("treats a write that is only an unknown escape as input-less", () => {
    // The last alternative matches `ESC` plus any final byte; `ESC c` is a full reset.
    expect(typedText(`${ESC}c`)).toBeNull();
  });
});

describe("WRITE_BURST_MS", () => {
  it("is the two seconds the evidence supports: a slow round trip, shorter than the pause before the next command", () => {
    expect(WRITE_BURST_MS).toBe(2_000);
  });
});
