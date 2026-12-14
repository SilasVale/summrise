import { apiEncodeComponent, runLinkHashDecision, runParseLinkDecision } from "./logic";

/** A run named in the URL: which machine it ran on and which record to open. */
export type RunLink = { deviceId: string; runId: string };

/**
 * The URL fragment Activity writes when it opens a run: `#run/<device>/<run>`, both percent-encoded.
 * A fragment, not a path: the console is one file with no router, and a fragment is not sent to the
 * console on reload.
 *
 * The assembly is Rust's (`run_link_hash_json` in device/console-logic); the two
 * `encodeURIComponent` spellings are precomputed here through the seam's existing wasm
 * encoder, so a lone surrogate throws exactly where it did.
 */
export function runLink(deviceId: string, runId: string): string {
  return runLinkHashDecision(deviceId, runId, apiEncodeComponent(deviceId), apiEncodeComponent(runId));
}

/** Read a run link; anything that is not exactly one device and one run is not a link. */
export function parseRunLink(hash: string): RunLink | null {
  return runParseLinkDecision(hash);
}
