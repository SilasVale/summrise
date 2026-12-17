// The typed twin of `hub-entry.js` (hand-written CJS): the local-first main-window entry —
// local-entry port resolution, the local-or-offline target choice and the local document tripwire.
// The hub/public-console origin is retired; no export here names a remote origin.
export const DEFAULT_LOCAL_PORT: number;
export const LOCAL_PORT_ENV: string;
export const LOCAL_DOCUMENT_PATHS: readonly string[];

export interface LocalEntryOptions {
  env?: NodeJS.ProcessEnv;
  configPort?: number | null;
  devicePortFile?: number | null;
  defaultPort?: number;
}

export interface EntryTargetInput {
  localReachable?: boolean;
  localBase?: string;
}

export type EntryTarget =
  | { kind: "local"; url: string }
  | { kind: "offline" };

export function validateOrigin(value: unknown): string | null;
export function isLocalEntryPage(url: string, agentBase: string | null | undefined): boolean;
export function isAdmittedEntryPage(
  url: string,
  origins?: { agentBase?: string | null },
): boolean;
export function localEntryBase(options?: LocalEntryOptions): string;
export function chooseEntryTarget(input?: EntryTargetInput): EntryTarget;
