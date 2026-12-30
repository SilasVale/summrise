// The fallbacks in terminalTheme()/searchDecorations() only run where the sheet is absent
// (jsdom), but they are still a copy of the palette. This test keeps that copy equal to
// tokens.css, the sheet generated from device/ui: a remembered literal once painted the old
// warm terminal palette wherever the sheet did not load. The palette is the source, not memory.
import { describe, expect, it, beforeEach, afterEach } from "vitest";
import { resetLocaleForTest } from "./local/locale";

// The shared test setup pins the legacy suite to Chinese; these English assertions pin English.
beforeEach(() => {
  resetLocaleForTest("en");
});

afterEach(() => {
  resetLocaleForTest("en");
});
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { ToolError } from "./terminal";
import {
  isClientOwnedSession,
  searchDecorations,
  sessionAccessRefusal,
  sessionRefusal,
  terminalFault,
  terminalTheme,
  type SessionAccessCode
} from "./terminalWorkspaceHelpers";

const here = path.dirname(fileURLToPath(import.meta.url));
const tokensCss = readFileSync(path.join(here, "tokens.css"), "utf8");

function declared(name: string): string | undefined {
  return tokensCss.match(new RegExp(`--${name}\\s*:\\s*([^;}]+)`))?.[1].trim();
}

/** A token's value with var() chains followed, exactly as the sheet resolves it. */
function resolved(name: string): string {
  let value = declared(name);
  for (let i = 0; i < 10 && value?.startsWith("var("); i++) {
    value = declared(value.slice("var(--".length, -")".length));
  }
  if (!value) throw new Error(`tokens.css does not declare --${name}`);
  return value;
}

const THEME: Record<string, string> = {
  background: "term-canvas", foreground: "ink", cursor: "accent", cursorAccent: "term-canvas",
  selectionBackground: "term-selection", black: "term-black", red: "term-red",
  green: "term-green", yellow: "term-yellow", blue: "term-blue", magenta: "term-magenta",
  cyan: "term-cyan", white: "term-white", brightBlack: "ink-muted",
  brightRed: "term-red", brightGreen: "term-green", brightYellow: "term-yellow",
  brightBlue: "term-blue", brightMagenta: "term-magenta", brightCyan: "term-cyan",
  brightWhite: "ink"
};

const DECORATIONS: Record<string, string> = {
  matchBackground: "term-selection", matchBorder: "accent", matchOverviewRuler: "accent",
  activeMatchBackground: "accent-soft", activeMatchBorder: "accent",
  activeMatchColorOverviewRuler: "accent"
};

describe("the terminal fallback palette", () => {
  it("terminalTheme() falls back to the page's tokens, not a remembered palette", () => {
    const theme = terminalTheme() as Record<string, string>;
    for (const [field, token] of Object.entries(THEME)) {
      expect(theme[field], field).toBe(resolved(token));
    }
  });

  it("searchDecorations() falls back to the page's tokens", () => {
    const decorations = searchDecorations() as Record<string, string>;
    for (const [field, token] of Object.entries(DECORATIONS)) {
      expect(decorations[field], field).toBe(resolved(token));
    }
  });
});

describe("isClientOwnedSession", () => {
  const cases: {
    label: string;
    holder: Parameters<typeof isClientOwnedSession>[0]["holder"];
    owned: boolean;
  }[] = [
    { label: "mesh", holder: { kind: "mesh" }, owned: true },
    { label: "mesh without a token id", holder: { kind: "mesh", token_id: null }, owned: true },
    { label: "token", holder: { kind: "token", token_id: "tok-1" }, owned: true },
    { label: "grant", holder: { kind: "grant" }, owned: true },
    { label: "install", holder: { kind: "install" }, owned: false },
    { label: "panel", holder: { kind: "panel" }, owned: false },
    { label: "console", holder: { kind: "console", token_id: "operator" }, owned: false },
    { label: "absent holder", holder: undefined, owned: false },
    { label: "empty holder", holder: {}, owned: false },
    { label: "empty kind", holder: { kind: "" }, owned: false },
    { label: "unknown kind", holder: { kind: "unknown-door" }, owned: false }
  ];

  it.each(cases)("$label is client-owned: $owned", ({ holder, owned }) => {
    expect(isClientOwnedSession({ holder })).toBe(owned);
  });
});

describe("sessionAccessRefusal", () => {
  const cases: {
    code: SessionAccessCode;
    message: string;
    mentions: string[];
    nextAction: RegExp;
  }[] = [
    {
      code: "session_not_owned",
      message: "terminal.read: session_not_owned: session s1 belongs to another holder",
      mentions: ["Only the client that opened this session can read or change it"],
      nextAction: /Open a new session, or detach this tab\./
    },
    {
      code: "txn_required",
      message: "terminal.read: txn_required: this machine call needs a working transaction",
      mentions: ["no working transaction the page can use", "Another client may own it, or its transaction ended"],
      nextAction: /Open a new session, or try again\./
    },
    {
      code: "session_required",
      message: "terminal.read: session_required: this call must ride a session",
      mentions: ["no working transaction the page can use", "Another client may own it, or its transaction ended"],
      nextAction: /Open a new session, or try again\./
    },
    {
      code: "txn_session_mismatch",
      message: "terminal.read: txn_session_mismatch: that transaction belongs to another session",
      mentions: ["transaction belongs to another session"],
      nextAction: /Open a new session, or try again\./
    },
    {
      code: "txn_unknown",
      message: "terminal.read: txn_unknown: no transaction with that id is open on this device",
      mentions: ["transaction is gone", "The machine may have restarted"],
      nextAction: /Open a new session\./
    },
    {
      code: "txn_ended",
      message: "terminal.read: txn_ended: that transaction has ended; begin a new one",
      mentions: ["transaction is gone", "The machine may have restarted"],
      nextAction: /Open a new session\./
    }
  ];

  it.each(cases)("names $code and its next action", ({ code, message, mentions, nextAction }) => {
    const refusal = sessionAccessRefusal(new ToolError(message, 200, null, true));
    expect(refusal).not.toBeNull();
    expect(refusal!.code).toBe(code);
    expect(refusal!.sentence).toContain(`(${code})`);
    for (const mention of mentions) expect(refusal!.sentence).toContain(mention);
    expect(refusal!.sentence).toMatch(/stopped/);
    expect(refusal!.sentence).toMatch(nextAction);
    // The same device refusal is not a console or grant refusal, so it never invokes that path.
    expect(sessionRefusal(new ToolError(message, 200, null, true))).toBeNull();
  });

  it("accepts a code word at the start or end of the device sentence", () => {
    expect(sessionAccessRefusal(new ToolError("txn_required", 200, null, true))?.code).toBe(
      "txn_required"
    );
    expect(
      sessionAccessRefusal(new ToolError("terminal.read refused: txn_ended", 200, null, true))?.code
    ).toBe("txn_ended");
  });

  it("ignores a code word embedded in a longer word", () => {
    const embedded = new ToolError(
      "terminal.read: txn_required_extra: not a code word; my_txn_required is a name",
      200,
      null,
      true
    );
    expect(sessionAccessRefusal(embedded)).toBeNull();
  });

  it("returns null for a console or grant refusal", () => {
    expect(sessionAccessRefusal(new ToolError("grant_expired", 403))).toBeNull();
    expect(sessionAccessRefusal(new ToolError("grant_expired", 403, null, true))).toBeNull();
    expect(sessionAccessRefusal(new ToolError("grant_device_mismatch", 403))).toBeNull();
    expect(
      sessionAccessRefusal(new ToolError("terminal.read: txn_required: ...", 403, null, false))
    ).toBeNull();
  });

  it("returns null for a non-device ToolError or a plain Error with the same words", () => {
    expect(
      sessionAccessRefusal(new ToolError("terminal.read: txn_required: ...", 200, null, false))
    ).toBeNull();
    expect(sessionAccessRefusal(new Error("terminal.read: txn_required: ..."))).toBeNull();
  });

  it("keeps grant refusals on sessionRefusal's path", () => {
    expect(sessionRefusal(new ToolError("grant_expired", 403))).toBe(
      "The session expired before the call reached the machine. Reload the page."
    );
  });
});

describe("terminalFault for JSON-RPC answers", () => {
  it("explains argument and authorization answers instead of calling the machine unreachable", () => {
    const args = terminalFault(
      new ToolError("terminal.read: unknown field limit", 200, -32602, true)
    );
    expect(args).toMatch(/arguments did not fit \(-32602\)/i);
    expect(args).toMatch(/different versions/i);
    expect(args).not.toMatch(/unreachable/i);

    const denied = terminalFault(new ToolError("terminal.read: not permitted", 200, -32001, true));
    expect(denied).toMatch(/not authorized for it \(-32001\)/i);
    expect(denied).toMatch(/permissions/i);
    expect(denied).not.toMatch(/unreachable/i);
  });

  it("keeps the transport sentence for a lost connection", () => {
    const lost = terminalFault(new ToolError("Failed to fetch", 0));
    expect(lost).toMatch(/machine is unreachable/i);
    expect(lost).not.toMatch(/-32602/);
  });
});
