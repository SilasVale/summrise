export const DEFAULT_CONSOLE_URL: string;
export const CONSOLE_ENV: string;
export const CONSOLE_FILE: string;
export const PROBE_TIMEOUT_MS: number;

export type ConsoleFileState =
  | { state: "absent" }
  | { state: "named"; url: string }
  | { state: "unnamed" }
  | { state: "unreadable" };

export interface ShellFacts {
  version?: string;
  electronVersion?: string;
  health?: string;
  consoleUrl?: string | null;
  localUrl?: string;
  logFolder?: string;
}

export function validateConsoleUrl(value: unknown): string | null;
export function parseConsoleFile(text: string): ConsoleFileState;
export function consoleFilePath(env?: NodeJS.ProcessEnv): string;
export function readConsoleFile(env?: NodeJS.ProcessEnv): ConsoleFileState;
export function configuredConsole(
  envValue: string | undefined,
  file: ConsoleFileState,
): string | null;
export function resolveConfiguredConsole(env?: NodeJS.ProcessEnv): string | null;
export function consoleLabel(consoleUrl: string | null | undefined): string;
export function chooseConsoleTarget(
  consoleUrl: string | null,
  reachable: boolean,
  localUrl: string,
): string;
export function probeTcp(url: string, timeoutMs?: number): Promise<boolean>;
export function shellLogFolder(env?: NodeJS.ProcessEnv, userData?: string): string;
export function diagnosticsText(facts: ShellFacts): string;
export function aboutText(facts: ShellFacts): string;
