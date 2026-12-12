/**
 * The Rust/WASM logic seam.
 *
 * The console page is React for rendering; the decisions are Rust. `device/console-logic` compiles
 * to one wasm module, and this file is the only place the page knows that: it decodes the module
 * bytes once, instantiates them, and exports the functions the components import. There is no fetch
 * and no second artifact — the bytes are inlined into the single HTML the console binary embeds.
 *
 * Top-level await is deliberate: a component must never render with half-loaded logic. The module is
 * 21 KB and compiles in single-digit milliseconds; the bundle waits for it, as it waits for its own
 * code.
 */
import init, {
  age as wasmAge,
  entry_identity_canonical_message,
  entry_identity_nonce_decision,
  entry_identity_normalize_host,
  entry_identity_parse_pin,
  entry_identity_pin_decision,
  entry_identity_pin_key,
  entry_identity_signature_decision,
  entry_identity_validate_document_json,
  retry_sentence,
  short_id,
} from "./wasm/console_logic";
import { CONSOLE_LOGIC_WASM_BASE64 } from "./wasm/console_logic_bg";

/** Decode the build-time base64 into the bytes wasm-bindgen instantiates from. */
function bytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const out = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) out[index] = binary.charCodeAt(index);
  return out;
}

await init({ module_or_path: bytes(CONSOLE_LOGIC_WASM_BASE64) });

/** The first twelve UTF-16 code units of an id, with an ellipsis only when something was cut. */
export function shortId(id: string): string {
  return short_id(id);
}

/** How long ago a device was last seen. `null` is the page's "never". */
export function age(ms: number | null): string {
  return wasmAge(ms === null ? Number.NaN : ms, Date.now());
}

/**
 * How long before `nowMs` a timestamp was.
 *
 * The same formatter as [`age`], with the clock supplied instead of read: a paused page stops at the
 * moment it was paused, and its age column must stop with it.
 */
export function ageAt(ms: number | null, nowMs: number): string {
  return wasmAge(ms === null ? Number.NaN : ms, nowMs);
}

/** The one sentence both surfaces use for a link that came back. */
export function retrySentence(attempts: number, reason: string): string {
  return retry_sentence(attempts, reason);
}

// ── Entry identity decisions ────────────────────────────────────────────────────────────────
//
// The Rust side (`entry_identity_*` in device/console-logic) answers with JSON text; this seam
// parses it once. The shapes below are structural copies of entryIdentity.ts's types on purpose:
// logic.ts must not import from the module that imports it. entryIdentity.ts adapts these into
// its verdicts, keeping the public API and every side effect (fetch, WebCrypto, storage, URL)
// on the TypeScript side.

/** A stored/presented entry-identity pin as the wasm reports it. */
export interface EntryIdentityPinData {
  device_id: string;
  spki_sha256: string | null;
}

/** A validated `entry.identity.v1` document as the wasm reports it. */
export interface EntryIdentityDocumentData {
  schema: string;
  device_id: string;
  tls: { mode: string; spki_sha256: string | null };
  host: string;
  nonce: string;
  issued_at_ms: number;
  signature: string;
}

/** A blocked verdict as the wasm reports it (`code` is narrowed by the caller). */
export interface EntryIdentityBlockedData {
  status: "blocked";
  code: string;
  message: string;
  deviceId: string | null;
}

/** The document-validation outcome: a validated document, or the blocked verdict naming the first defect. */
export type EntryIdentityValidateData =
  | { ok: true; document: EntryIdentityDocumentData; pin: EntryIdentityPinData; canonicalMessage: string }
  | { ok: false; blocked: EntryIdentityBlockedData };

/** The TOFU decision: store the presented pin, accept the stored one, or block. */
export interface EntryIdentityPinDecisionData {
  kind: "store" | "ok" | "blocked";
  blocked: EntryIdentityBlockedData | null;
}

function json<T>(text: string): T {
  return JSON.parse(text) as T;
}

/** The storage key a pin lives under, scoped to exactly one origin. */
export function entryIdentityPinKey(origin: string): string {
  return entry_identity_pin_key(origin);
}

/** Parse a stored pin, or `null` when absent or malformed. */
export function entryIdentityParsePin(raw: string | null): EntryIdentityPinData | null {
  const parsed = json<EntryIdentityPinData | null>(entry_identity_parse_pin(raw));
  return parsed === null ? null : { device_id: parsed.device_id, spki_sha256: parsed.spki_sha256 };
}

/** Normalize a presented host: port stripped, brackets off, lowercase. */
export function entryIdentityNormalizeHost(value: string): string {
  return entry_identity_normalize_host(value);
}

/** The canonical signed message; `issuedAtMsText` is the JS `String(number)` formatting. */
export function entryIdentityCanonicalMessage(
  deviceId: string,
  mode: string,
  spkiSha256: string | null,
  host: string,
  nonce: string,
  issuedAtMsText: string,
): string {
  return entry_identity_canonical_message(deviceId, mode, spkiSha256, host, nonce, issuedAtMsText);
}

/** Validate document JSON text against the expected nonce and normalized host. */
export function entryIdentityValidateDocument(
  rawJson: string,
  expectedNonce: string,
  expectedHost: string,
): EntryIdentityValidateData {
  return json<EntryIdentityValidateData>(
    entry_identity_validate_document_json(rawJson, expectedNonce, expectedHost),
  );
}

/** The request-nonce gate (32–128 lowercase hex). */
export function entryIdentityNonceDecision(
  nonce: string,
): { ok: boolean; blocked: EntryIdentityBlockedData | null } {
  return json(entry_identity_nonce_decision(nonce));
}

/** The signature-outcome gate: verified/unavailable proceed, rejected/failed block. */
export function entryIdentitySignatureDecision(
  outcome: "verified" | "rejected" | "unavailable" | "failed",
  deviceId: string,
): { blocked: EntryIdentityBlockedData | null; signatureVerified: boolean } {
  return json(entry_identity_signature_decision(outcome, deviceId));
}

/** The TOFU decision for one stored raw pin against the presented pin. */
export function entryIdentityPinDecision(
  storedRaw: string | null,
  deviceId: string,
  spkiSha256: string | null,
): EntryIdentityPinDecisionData {
  return json(entry_identity_pin_decision(storedRaw, deviceId, spkiSha256));
}
