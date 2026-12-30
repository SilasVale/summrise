import type { HostFacts } from "./api";

/** The environment variable a Windows device reads for its configured terminal shell. */
export const TERMINAL_SHELL_ENV = "SUMMRISE_TERMINAL_SHELL";

/** What the page should do about `terminal.create`'s `shell` for a local pty. */
export type TerminalShell =
  | { kind: "shell"; shell: string }
  | { kind: "default" }
  | { kind: "missing" };

/** The refusal sentence with the code word, for a hidden session that cannot start. */
export const TERMINAL_SHELL_MISSING_DETAIL =
  `terminal_shell_required: no terminal shell is configured on this machine; set ${TERMINAL_SHELL_ENV} on the machine (for example C:\\Windows\\System32\\cmd.exe or powershell.exe), then try again.`;

/** The error state a person sees when a Windows device has no configured terminal shell. */
export const TERMINAL_SHELL_MISSING_SENTENCE =
  `Could not open a terminal: no terminal shell is configured on this machine. Set ${TERMINAL_SHELL_ENV} on the machine (for example C:\\Windows\\System32\\cmd.exe or powershell.exe), then try again.`;

/**
 * Interpret a `host.facts` answer for a local pty create.
 *
 * A non-empty `terminal_shell` is passed as `shell`. A Windows device that answers `null` says it
 * has no configured shell, so the page stops with the env-var next action instead of asking the
 * device for a shell it will refuse. `undefined` is an older device that still discovers its own
 * default: the page leaves `shell` out and lets that device decide. Unix keeps its own `bash`
 * default when the fact is null.
 */
export function terminalShellFromHostFacts(facts: HostFacts): TerminalShell {
  const shell = facts.terminal_shell;
  if (typeof shell === "string" && shell !== "") return { kind: "shell", shell };
  if (facts.os?.name === "Windows" && shell === null) return { kind: "missing" };
  return { kind: "default" };
}

/** Add the configured shell to a pty create; other kinds and a default are sent as given. */
export function withTerminalShell(
  args: Record<string, unknown>,
  state: TerminalShell
): Record<string, unknown> {
  if (args.kind !== "pty") return args;
  if (typeof args.shell === "string" && args.shell !== "") return args;
  return state.kind === "shell" ? { ...args, shell: state.shell } : args;
}

/** Whether a failure is the device's missing-Windows-shell refusal. */
export function terminalShellRequired(cause: unknown): boolean {
  const text = cause instanceof Error ? cause.message : String(cause);
  return /\bterminal_shell_required\b/.test(text);
}

/**
 * Read `host.facts` for the shell decision.
 *
 * `call` is the page's one device call site for the caller (`callTool` when a session transaction
 * may be involved, `sendToolCall` for the hidden work session). An unreadable answer is not a
 * failure of its own: the page leaves `shell` out and `terminal.create`'s own answer stays
 * authoritative.
 */
export async function readTerminalShell(
  call: (name: string, args: Record<string, unknown>) => Promise<string>
): Promise<TerminalShell> {
  try {
    const raw = JSON.parse(await call("host.facts", {})) as unknown;
    if (raw !== null && typeof raw === "object" && !Array.isArray(raw)) {
      const facts = raw as HostFacts & { ok?: unknown };
      if (facts.ok !== false) return terminalShellFromHostFacts(facts);
    }
  } catch {
    /* the facts are an optimisation; the create's own refusal stays authoritative */
  }
  return { kind: "default" };
}
