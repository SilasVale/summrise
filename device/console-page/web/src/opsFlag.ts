/**
 * Ops rollout switch. The default (and every build with the flag unset) is `off`: the legacy
 * console renders byte-for-byte and none of the new Ops components mount.
 *
 * Detection is runtime and deliberately narrow: the flag the console stamps into the page at serve
 * time wins, then an explicit host/test override, then the Vite `VITE_SUMMRISE_OPS_STREAM` env
 * (used only by gate harnesses that rebuild with it set). The ONLY value that mounts the ops web is
 * the literal `local` — the same literal the console's `OpsMode` parses (O1-L2). `on` is a
 * device-wire-only stage and is Off for console ops; `relay` is out of O1; unset, empty, `off`,
 * `shadow` and every malformed casing are off. No case-fold, no trimming.
 */
export type OpsStreamFlag = "local" | "relay" | "off";

/**
 * The flag the console injected into this page. The placeholder an unbuilt page carries is not a
 * claim, so it falls through to the host/Vite overrides; an injected `off` is a real value.
 */
function injectedFlag(): string | null {
  if (typeof document === "undefined") return null;
  const content = document
    .querySelector('meta[name="ops-stream"]')
    ?.getAttribute("content");
  if (content == null || content === "" || content === "__OPS_STREAM__") return null;
  return content;
}

function rawFlag(): string {
  const injected = injectedFlag();
  if (injected !== null) return injected;
  const g = globalThis as Record<string, unknown>;
  const env = (import.meta as unknown as { env?: Record<string, string> }).env;
  const value = g.SUMMRISE_OPS_STREAM ?? env?.VITE_SUMMRISE_OPS_STREAM ?? g.SUMMRISE_OPS_STREAM_MODE;
  return value == null ? "off" : String(value);
}

export function opsStreamFlag(): OpsStreamFlag {
  const value = rawFlag();
  if (value === "local") return "local";
  if (value === "relay") return "relay";
  return "off";
}

export function opsStreamEnabled(): boolean {
  return opsStreamFlag() === "local";
}

/** Test/host helper; never called by the app. */
export function setOpsStream(value: "on" | "off" | string): void {
  (globalThis as Record<string, unknown>).SUMMRISE_OPS_STREAM = value;
}

export function clearOpsStream(): void {
  delete (globalThis as Record<string, unknown>).SUMMRISE_OPS_STREAM;
}
