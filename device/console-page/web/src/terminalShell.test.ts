import { describe, expect, it } from "vitest";
import type { HostFacts } from "./api";
import { TERMINAL_SHELL_MISSING_SENTENCE, terminalShellFromHostFacts, withTerminalShell } from "./terminalShell";

describe("the page's terminal shell decision", () => {
  it("passes a configured shell to a pty and leaves other kinds alone", () => {
    const state = terminalShellFromHostFacts({ os: { name: "Windows" }, terminal_shell: "powershell.exe" });
    expect(state).toEqual({ kind: "shell", shell: "powershell.exe" });
    expect(withTerminalShell({ kind: "pty", goal: "g" }, state)).toEqual({
      kind: "pty",
      goal: "g",
      shell: "powershell.exe"
    });
    expect(withTerminalShell({ kind: "ssh", host: "h" }, state)).toEqual({ kind: "ssh", host: "h" });
  });

  it("keeps a caller-supplied shell instead of the host fact", () => {
    const state = terminalShellFromHostFacts({ os: { name: "Windows" }, terminal_shell: "cmd.exe" });
    expect(withTerminalShell({ kind: "pty", shell: "powershell.exe" }, state)).toEqual({
      kind: "pty",
      shell: "powershell.exe"
    });
  });

  it("stops a Windows pty when the device reports no configured shell", () => {
    const state = terminalShellFromHostFacts({ os: { name: "Windows" }, terminal_shell: null });
    expect(state).toEqual({ kind: "missing" });
    expect(TERMINAL_SHELL_MISSING_SENTENCE).toContain("SUMMRISE_TERMINAL_SHELL");
    expect(TERMINAL_SHELL_MISSING_SENTENCE.startsWith("Could not")).toBe(true);
  });

  it("keeps the Unix default when the fact is null or absent", () => {
    const linux: HostFacts = { os: { name: "linux" }, terminal_shell: null };
    expect(terminalShellFromHostFacts(linux)).toEqual({ kind: "default" });
    // An older device that predates the fact still discovers its own default; omitting the field
    // lets it do so.
    expect(terminalShellFromHostFacts({ os: { name: "Windows" } })).toEqual({ kind: "default" });
    expect(withTerminalShell({ kind: "pty" }, { kind: "default" })).toEqual({ kind: "pty" });
  });
});
