/**
 * Device-local context + B5 bootstrap (panel-retirement S0 prototype; the S3.5 root signal).
 *
 * **THE ADDRESS STOPPED DECIDING WHEN THE ROOT FLIPPED (S3, design §3).** Device-local used to be a
 * prefix: the device mounted this bundle under `/console-app`, and no console-served deployment
 * uses that prefix, so a page loaded there knew it was the device's own local surface. S3 made `/`
 * the canonical local URL - and `/` is the console's URL too - so the path no longer tells the two
 * apart. The design's signal is the bootstrap token: only the device's loopback router answers
 * `/api/panel/bootstrap` (loopback peer + allowlisted Host + this boot's state), so a page holding
 * this boot's panel token was served by the device. Token presence is the signal; the legacy
 * mount stays as the alias's compatibility, and a console-served copy of the bundle never gets a
 * token.
 *
 * The token itself never rides in the bundle. In device-local context the page mints a
 * single-use, short-TTL ticket from loopback (`GET /api/panel/bootstrap`) and redeems it once
 * (`POST /api/panel/bootstrap/redeem`); the redeemed panel token is kept in memory only -
 * never localStorage, never logged. Detection is a hint, not a credential: every panel API
 * still re-authorizes per request.
 */

import type { Session } from "./api";
import { fetchWithTimeout } from "./net/timeouts";

export const DEVICE_LOCAL_PREFIX = "/console-app";

/** The transition alias: an address only the device serves. */
function onLegacyMount(pathname: string): boolean {
  return pathname === DEVICE_LOCAL_PREFIX || pathname.startsWith(`${DEVICE_LOCAL_PREFIX}/`);
}

/**
 * True when `pathname` is an address the device may be serving: the canonical root, or the
 * transition alias. The console serves the root too, so this only says "ask the bootstrap" -
 * [`isDeviceLocalPath`] is the answer.
 */
export function isDeviceLocalEntry(pathname: string): boolean {
  return pathname === "/" || onLegacyMount(pathname);
}

/**
 * True when this page is in device-local context.
 *
 * The deciding fact is the bootstrapped panel token (design §3): it is only mintable from the
 * device's loopback router, so its presence means the device served this page - at `/` or any
 * other path of that origin. Before the asynchronous bootstrap lands, the legacy mount still
 * answers yes on its own (no console-served deployment uses `/console-app`); the root does not,
 * because a console-served page at `/` is indistinguishable from the device's until the bootstrap
 * answers. A console-served copy never receives the token and stays non-local.
 */
export function isDeviceLocalPath(pathname: string): boolean {
  if (localScopeConfirmed) return true;
  if (cachedPanelToken !== null) return true;
  return onLegacyMount(pathname);
}

type FetchFn = (input: string, init?: RequestInit) => Promise<Response>;

let cachedPanelToken: string | null = null;
let inflight: Promise<string | null> | null = null;
/**
 * The local-first entry's one scope signal, set from `/session`'s `scope: "local"` by the page
 * shell. It is not a credential: every local route still re-authorizes by loopback peer + Host +
 * same-origin. It exists so the device-local sub-features of the reused tabs recognise the local
 * origin even though the retired panel bootstrap answers 404 there.
 */
let localScopeConfirmed = false;

/** Record what `/session` said this origin is. The hub entry passes `false` (or nothing). */
export function noteLocalScope(scope: "local" | "hub" | undefined): void {
  localScopeConfirmed = scope === "local";
}

/** True once `/session` confirmed the local-first scope on this origin. */
export function isLocalScope(): boolean {
  return localScopeConfirmed;
}

/**
 * Whether this boot is the local-first entry, from the `/session` answer alone.
 *
 * The local-first page serves `/session` with `scope: "local"` on this machine's own loopback
 * origin; the legacy hub page and any console-served page answer without that scope. The boot
 * reads this before the retired entry-identity / panel-bootstrap probes: a local-first origin has
 * neither route, so asking for them was two 404s on every load. A refusal, timeout or malformed
 * answer is `null` and the boot keeps the hub reads; the page's own `/session` read still names
 * the failure.
 */
export async function probeLocalFirstSession(
  fetchFn: FetchFn = (input, init) => fetchWithTimeout(input, init, "bootstrap"),
): Promise<Session | null> {
  try {
    const response = await fetchFn("/session", { headers: { accept: "application/json" } });
    if (!response.ok) return null;
    const body = (await response.json()) as Partial<Session>;
    return body.scope === "local" ? (body as Session) : null;
  } catch {
    return null;
  }
}

/** The bootstrapped panel token, once fetched; null until then or when refused. */
export function deviceLocalPanelToken(): string | null {
  return cachedPanelToken;
}

/**
 * Fetch (once) and cache the panel token for device-local API calls. Returns null outside a
 * device-local entry or on any refusal - callers treat null as "no local door", never as
 * an error worth retrying in a loop. Concurrent callers (a double-invoked boot effect)
 * share one mint+redeem: tickets are single-use, so a second mint would be waste, not error.
 */
export async function fetchBootstrapPanelToken(
  pathname: string,
  // The default door is bounded as bootstrap work: mint+redeem is what the page waits on before it
  // can draw, and an unbounded default would let a silent router hold the mount forever. A caller
  // that injects its own fetch (a test seam, or the boot's own) decides its deadline; main.tsx
  // passes the same bootstrap-bounded one.
  fetchFn: FetchFn = (input, init) => fetchWithTimeout(input, init, "bootstrap"),
): Promise<string | null> {
  if (!isDeviceLocalEntry(pathname)) return null;
  if (cachedPanelToken) return cachedPanelToken;
  if (inflight) return inflight;
  inflight = bootstrapOnce(fetchFn).finally(() => {
    inflight = null;
  });
  return inflight;
}

async function bootstrapOnce(fetchFn: FetchFn): Promise<string | null> {

  const mint = await fetchFn("/api/panel/bootstrap", {
    headers: { accept: "application/json" },
  });
  if (!mint.ok) return null;
  const minted = (await mint.json()) as { ticket?: unknown; local?: unknown };
  if (minted.local !== true || typeof minted.ticket !== "string" || minted.ticket === "") {
    return null;
  }

  const redeem = await fetchFn("/api/panel/bootstrap/redeem", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ ticket: minted.ticket }),
  });
  if (!redeem.ok) return null;
  const redeemed = (await redeem.json()) as { panel_token?: unknown; local?: unknown };
  if (redeemed.local !== true || typeof redeemed.panel_token !== "string" || redeemed.panel_token === "") {
    return null;
  }
  cachedPanelToken = redeemed.panel_token;
  return cachedPanelToken;
}

/** Test seam: forget the cached token so each case starts unbootstrapped. */
export function resetDeviceLocalBootstrapForTest(): void {
  cachedPanelToken = null;
  inflight = null;
  localScopeConfirmed = false;
}
