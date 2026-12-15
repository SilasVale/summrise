// The typed twin of `hub-entry.js` (hand-written CJS): main-window origin selection, the
// configured-hub-origin precedence, the local-entry port, the hub probe and the document tripwire.
export const DEFAULT_HUB_ORIGIN: string;
export const DEFAULT_LOCAL_PORT: number;
export const HUB_ORIGIN_ENV: string;
export const HUB_ORIGIN_FILE: string;
export const HUB_ORIGIN_FLAG: string;
export const LOCAL_PORT_ENV: string;
export const HUB_DOCUMENT_PATHS: readonly string[];
export const LOCAL_DOCUMENT_PATHS: readonly string[];
export const HUB_PROBE_TIMEOUT_MS: number;
export const SESSION_PROBE_TIMEOUT_MS: number;

export type HubOriginSource = "argv" | "env" | "session" | "file" | "default";

export interface HubOriginResolution {
  origin: string | null;
  source: HubOriginSource;
  error?: string;
}

export interface HubOriginFileState {
  state: "absent" | "named" | "invalid" | "unreadable";
  origin?: string;
  raw?: string;
  error?: string;
}

export interface LocalSessionHubOrigin {
  state: "named" | "absent" | "invalid" | "unreachable";
  origin?: string;
  raw?: string;
  error?: string;
}

export interface HubProbeOptions {
  fetchImpl?: typeof fetch;
  timeoutMs?: number;
}

export interface ResolveHubOriginInput {
  argv?: readonly string[];
  env?: NodeJS.ProcessEnv;
  sessionHubOrigin?: string | LocalSessionHubOrigin;
  fileState?: HubOriginFileState;
  productDefault?: string | null;
}

export interface LocalEntryOptions {
  env?: NodeJS.ProcessEnv;
  configPort?: number | null;
  devicePortFile?: number | null;
  defaultPort?: number;
}

export interface EntryTargetInput {
  hubOrigin?: string | null;
  hubReachable?: boolean;
  localReachable?: boolean;
  localBase?: string;
}

export type EntryTarget =
  | { kind: "hub"; url: string }
  | { kind: "local"; url: string }
  | { kind: "offline" };

export function validateOrigin(value: unknown): string | null;
export function isHubEntryPage(url: string, hubOrigin: string | null | undefined): boolean;
export function isLocalEntryPage(url: string, agentBase: string | null | undefined): boolean;
export function isAdmittedEntryPage(
  url: string,
  origins: { hubOrigin?: string | null; agentBase?: string | null },
): boolean;
export function hubProbeUrl(origin: string): string;
export function parseHubOriginArg(argv?: readonly string[]): {
  present: boolean;
  value?: string;
  error?: string;
};
export function readHubOriginFile(env?: NodeJS.ProcessEnv, installRoot?: string): HubOriginFileState;
export function readLocalSessionHubOrigin(
  localBase: string,
  options?: { fetchImpl?: typeof fetch; timeoutMs?: number },
): Promise<LocalSessionHubOrigin>;
export function resolveHubOrigin(input?: ResolveHubOriginInput): HubOriginResolution;
export function localEntryBase(options?: LocalEntryOptions): string;
export function chooseEntryTarget(input?: EntryTargetInput): EntryTarget;
export function probeHub(origin: string | null | undefined, options?: HubProbeOptions): Promise<boolean>;
