/**
 * M0 rollout switch. Default (and every production build on the target SHA) is `off`: the legacy
 * shell is rendered byte-for-byte and none of the new Ops components mount.
 *
 * There is no build-time flag on the target SHA, so detection is runtime and deliberately narrow:
 * an explicit host/test override wins, then the Vite `VITE_SUMMRISE_OPS_STREAM` env (used only by
 * gate harnesses that rebuild with it set). Anything else — including an unset value — is `off`.
 */
function rawFlag(): string {
  const g = globalThis as Record<string, unknown>;
  const env = (import.meta as unknown as { env?: Record<string, string> }).env;
  const value = g.SUMMRISE_OPS_STREAM ?? env?.VITE_SUMMRISE_OPS_STREAM ?? g.SUMMRISE_OPS_STREAM_MODE;
  return value == null ? "off" : String(value);
}

export function opsStreamEnabled(): boolean {
  return rawFlag().trim().toLowerCase() === "on";
}

/** Test/host helper; never called by the app. */
export function setOpsStream(value: "on" | "off" | string): void {
  (globalThis as Record<string, unknown>).SUMMRISE_OPS_STREAM = value;
}

export function clearOpsStream(): void {
  delete (globalThis as Record<string, unknown>).SUMMRISE_OPS_STREAM;
}
