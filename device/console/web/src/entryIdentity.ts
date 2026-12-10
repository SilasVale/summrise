// The page-side entry identity pin (brief C3-7, web half).
//
// A page served from a device door (`/entry/identity`, C3-1) must not quietly
// trust whichever device answers on that origin today. This module fetches the
// device's signed `entry.identity.v1` document, verifies its Ed25519 signature
// with WebCrypto (the device id IS the public key, 64 lowercase hex, so the
// document carries its own verifier), and pins `{device_id, spki_sha256}` in
// storage under a key scoped to the origin: trust-on-first-use on the first
// visit, a hard block when either half changes afterwards.
//
// Fail-closed by default: a malformed document, a nonce echo that is not the
// nonce this page sent, a host that is not this origin's host, a bad signature,
// a corrupt stored pin, or an unreachable identity endpoint all block. Two
// deliberate exceptions, both pinned by the tests:
//   - a 404 means this origin has no identity route at all (the loopback
//     console), so the page is not an entry origin and the check does not
//     apply — nothing is pinned and nothing blocks;
//   - when no signature verifier is available at all (an injected verifier
//     answering `null`, or a browser without WebCrypto Ed25519) the check
//     proceeds unverified and says so in the verdict: the documented residual
//     of the brief. A verifier that runs and rejects still blocks.
//
// Freshness needs no wall clock: the caller-chosen nonce is inside the signed
// canonical message, so a replayed document fails the nonce echo. The signed
// `issued_at_ms` is therefore validated as a non-negative integer only.

/** The schema string of the C3-1 identity document; also the first signed line. */
export const ENTRY_IDENTITY_SCHEMA = "entry.identity.v1";

/** The pin stored per origin: the device's identity and (direct mode) its TLS SPKI hash. */
export interface EntryIdentityPin {
  device_id: string;
  spki_sha256: string | null;
}

/** The `/entry/identity` document (`entry.identity.v1`). */
export interface EntryIdentityDocument {
  schema: string;
  device_id: string;
  tls: { mode: string; spki_sha256: string | null };
  host: string;
  nonce: string;
  issued_at_ms: number;
  signature: string;
}

/** The storage surface the pin needs; `localStorage` satisfies it structurally. */
export interface EntryIdentityStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
}

/** What a signature verifier is asked about. */
export interface EntryIdentityVerifyInput {
  document: EntryIdentityDocument;
  /** The exact bytes (as text) the device signed, in the brief's literal field order. */
  canonicalMessage: string;
  /** The device id, which is the Ed25519 public key, 64 lowercase hex. */
  deviceId: string;
  /** The document's signature, 128 lowercase hex. */
  signatureHex: string;
}

/**
 * The verdict's verification hook: `true` verified, `false` rejected,
 * `null` unavailable (the check proceeds unverified, the documented residual).
 */
export type EntryIdentityVerifier = (
  input: EntryIdentityVerifyInput,
) => Promise<boolean | null> | boolean | null;

/** Everything `checkEntryIdentity` needs; every field is injectable for tests. */
export interface EntryIdentityDeps {
  /** The origin the pin is scoped to; defaults to `location.origin`. */
  origin?: string;
  /** The nonce this page sends and requires echoed back signed; generated when absent. */
  nonce?: string;
  /** The expected document host; defaults to the hostname of `origin`. */
  host?: string;
  /** Where the pin lives; defaults to the browser's guarded `localStorage`. */
  storage?: EntryIdentityStorage | null;
  /** How the document is fetched; defaults to the global `fetch`. */
  fetchFn?: typeof fetch;
  /** How the signature is verified; defaults to WebCrypto Ed25519. */
  verifySignature?: EntryIdentityVerifier;
}

/** Why a check blocked. Closed: the page shows one code and one sentence. */
export type EntryIdentityBlockCode =
  | "entry_identity_invalid"
  | "entry_identity_unavailable"
  | "entry_identity_pin_mismatch";

/** The outcome of one identity check. */
export type EntryIdentityVerdict =
  | {
      status: "ok";
      firstVisit: boolean;
      signatureVerified: boolean;
      pin: EntryIdentityPin;
      deviceId: string;
    }
  | {
      status: "blocked";
      code: EntryIdentityBlockCode;
      message: string;
      deviceId: string | null;
    }
  | { status: "not-entry-origin" };

const HEX64 = /^[0-9a-f]{64}$/;
const HEX128 = /^[0-9a-f]{128}$/;

const ED25519 = { name: "Ed25519" } as unknown as AlgorithmIdentifier;

function blocked(
  code: EntryIdentityBlockCode,
  sentence: string,
  deviceId: string | null = null,
): EntryIdentityVerdict {
  return { status: "blocked", code, message: `${code}: ${sentence}`, deviceId };
}

/** The storage key a pin lives under, scoped to exactly one origin. */
export function entryIdentityPinKey(origin: string): string {
  return `summrise.entryIdentity.pin:${origin}`;
}

/**
 * Parse a stored pin, or `null` when the raw value is absent or malformed.
 * Only the exact stored shape re-enters: any other device id or SPKI form is
 * not a pin this module would have written.
 */
export function parseEntryIdentityPin(raw: string | null | undefined): EntryIdentityPin | null {
  if (raw === null || raw === undefined || raw === "") return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
  const candidate = parsed as { device_id?: unknown; spki_sha256?: unknown };
  if (typeof candidate.device_id !== "string" || !HEX64.test(candidate.device_id)) return null;
  if (candidate.spki_sha256 === null) return { device_id: candidate.device_id, spki_sha256: null };
  if (typeof candidate.spki_sha256 === "string" && HEX64.test(candidate.spki_sha256)) {
    return { device_id: candidate.device_id, spki_sha256: candidate.spki_sha256 };
  }
  return null;
}

/** The browser's `localStorage`, or `null` when the property itself refuses (private mode). */
export function browserEntryIdentityStorage(): EntryIdentityStorage | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/**
 * The exact bytes the device signs: the schema and fields `entry.identity.v1`
 * binds, newline-joined in the brief's literal order, with the SPKI line empty
 * in proxy mode. The tests rebuild this order independently, so a wrong order
 * here cannot agree with itself.
 */
export function canonicalEntryIdentityMessage(document: EntryIdentityDocument): string {
  return [
    ENTRY_IDENTITY_SCHEMA,
    document.device_id,
    document.tls.mode,
    document.tls.spki_sha256 ?? "",
    document.host,
    document.nonce,
    String(document.issued_at_ms),
  ].join("\n");
}

function hexToBytes(hexValue: string): Uint8Array {
  const bytes = new Uint8Array(hexValue.length / 2);
  for (let index = 0; index < bytes.length; index += 1) {
    bytes[index] = Number.parseInt(hexValue.slice(index * 2, index * 2 + 2), 16);
  }
  return bytes;
}

function randomNonceHex(): string | null {
  const cryptoObject = globalThis.crypto;
  if (!cryptoObject || typeof cryptoObject.getRandomValues !== "function") return null;
  const bytes = new Uint8Array(16);
  try {
    cryptoObject.getRandomValues(bytes);
  } catch {
    return null;
  }
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/**
 * The host `expected` is compared against: the origin's hostname (no port, no
 * brackets, lowercase), matching what the door signs from the `Host` header.
 * `URL` keeps the brackets on an IPv6 hostname, so they are stripped here.
 */
function hostOfOrigin(origin: string): string | null {
  try {
    const hostname = new URL(origin).hostname;
    const bare = hostname.startsWith("[") && hostname.endsWith("]") ? hostname.slice(1, -1) : hostname;
    return bare === "" ? null : bare.toLowerCase();
  } catch {
    return null;
  }
}

/** Normalize a presented host the way the door normalizes `Host`: port stripped, brackets off, lowercase. */
function normalizeHost(value: string): string {
  const trimmed = value.trim();
  const bare = trimmed.startsWith("[") && trimmed.includes("]") ? trimmed.slice(1, trimmed.indexOf("]")) : trimmed;
  const colon = bare.lastIndexOf(":");
  const withoutPort =
    colon > 0 &&
    !bare.slice(0, colon).includes(":") &&
    bare.slice(colon + 1) !== "" &&
    [...bare.slice(colon + 1)].every((char) => char >= "0" && char <= "9")
      ? bare.slice(0, colon)
      : bare;
  return withoutPort.toLowerCase();
}

interface ValidatedDocument {
  document: EntryIdentityDocument;
  pin: EntryIdentityPin;
}

/**
 * The document's shape, or a blocked verdict naming the first thing wrong.
 * Every field the signature binds is type-checked before it is canonicalized,
 * so malformed input never reaches the verifier.
 */
function validateDocument(
  raw: unknown,
  expectedNonce: string,
  expectedHost: string,
): ValidatedDocument | EntryIdentityVerdict {
  const invalid = (sentence: string, deviceId: string | null = null) =>
    blocked("entry_identity_invalid", sentence, deviceId);
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return invalid("the identity document is not an object");
  }
  const candidate = raw as Record<string, unknown>;
  const deviceId =
    typeof candidate.device_id === "string" && HEX64.test(candidate.device_id)
      ? candidate.device_id
      : null;
  if (candidate.schema !== ENTRY_IDENTITY_SCHEMA) return invalid("the identity document schema is not entry.identity.v1", deviceId);
  if (deviceId === null) return invalid("the device id is not an Ed25519 public key in lowercase hex", null);
  const tls = candidate.tls;
  if (typeof tls !== "object" || tls === null || Array.isArray(tls)) {
    return invalid("the identity document has no tls block", deviceId);
  }
  const { mode, spki_sha256: spki } = tls as { mode?: unknown; spki_sha256?: unknown };
  if (mode !== "direct" && mode !== "proxy") return invalid("the tls mode is neither direct nor proxy", deviceId);
  if (mode === "direct" && (typeof spki !== "string" || !HEX64.test(spki))) {
    return invalid("a direct document must carry the certificate SPKI hash as 64 lowercase hex", deviceId);
  }
  if (mode === "proxy" && spki !== null) return invalid("a proxy document must not carry an SPKI hash", deviceId);
  if (typeof candidate.host !== "string" || candidate.host.trim() === "") {
    return invalid("the identity document has no host", deviceId);
  }
  if (normalizeHost(candidate.host) !== expectedHost) {
    return invalid("the identity document was signed for a different host than this origin", deviceId);
  }
  if (typeof candidate.nonce !== "string" || candidate.nonce !== expectedNonce) {
    return invalid("the identity document does not echo this page's nonce", deviceId);
  }
  const issuedAtMs = candidate.issued_at_ms;
  if (typeof issuedAtMs !== "number" || !Number.isSafeInteger(issuedAtMs) || issuedAtMs < 0) {
    return invalid("the identity document's issued_at_ms is not a non-negative integer", deviceId);
  }
  if (typeof candidate.signature !== "string" || !HEX128.test(candidate.signature)) {
    return invalid("the signature is not 128 lowercase hex characters", deviceId);
  }
  const document: EntryIdentityDocument = {
    schema: ENTRY_IDENTITY_SCHEMA,
    device_id: deviceId,
    tls: { mode, spki_sha256: mode === "direct" ? (spki as string) : null },
    host: candidate.host,
    nonce: candidate.nonce,
    issued_at_ms: issuedAtMs,
    signature: candidate.signature,
  };
  return {
    document,
    pin: { device_id: deviceId, spki_sha256: mode === "direct" ? (spki as string) : null },
  };
}

/**
 * Verify with WebCrypto: `true`/`false` from this browser's Ed25519, or `null`
 * when this browser has no usable verifier (the documented residual). A
 * verifier that runs and rejects — or errors on the key or signature bytes —
 * is `false`, never `null`.
 */
async function webCryptoVerify(input: EntryIdentityVerifyInput): Promise<boolean | null> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle || typeof subtle.importKey !== "function" || typeof subtle.verify !== "function") return null;
  let publicKey: CryptoKey;
  try {
    publicKey = await subtle.importKey("raw", hexToBytes(input.deviceId) as BufferSource, ED25519, false, [
      "verify",
    ]);
  } catch (error) {
    return error instanceof Error && error.name === "NotSupportedError" ? null : false;
  }
  try {
    return await subtle.verify(
      ED25519,
      publicKey,
      hexToBytes(input.signatureHex) as BufferSource,
      new TextEncoder().encode(input.canonicalMessage),
    );
  } catch {
    return false;
  }
}

/**
 * Check this origin's entry identity and pin it (`localStorage`, per origin).
 *
 * First visit pins trust-on-first-use and reports `firstVisit` with the device
 * id for comparison against the fleet list; a later visit whose device id or
 * SPKI differs blocks as `entry_identity_pin_mismatch`. An origin with no
 * `/entry/identity` route answers `not-entry-origin` and pins nothing.
 */
export async function checkEntryIdentity(deps: EntryIdentityDeps = {}): Promise<EntryIdentityVerdict> {
  const origin = deps.origin ?? (typeof window !== "undefined" ? window.location.origin : "");
  const expectedHost = deps.host ? normalizeHost(deps.host) : hostOfOrigin(origin);
  if (expectedHost === null || expectedHost === "") {
    return blocked("entry_identity_invalid", "this page's origin has no usable host to bind the pin to");
  }

  const nonce = deps.nonce ?? randomNonceHex();
  if (nonce === null) {
    return blocked("entry_identity_unavailable", "this browser cannot mint the nonce the identity check sends");
  }
  if (!/^[0-9a-f]{32,128}$/.test(nonce)) {
    return blocked("entry_identity_invalid", "the request nonce is not 32 to 128 lowercase hex characters");
  }

  const fetchFn = deps.fetchFn ?? globalThis.fetch;
  if (typeof fetchFn !== "function") {
    return blocked("entry_identity_unavailable", "this browser cannot fetch the identity document");
  }
  const url = `${origin.replace(/\/+$/, "")}/entry/identity?nonce=${encodeURIComponent(nonce)}`;
  let response: Response;
  try {
    response = await fetchFn(url, { headers: { Accept: "application/json" } });
  } catch {
    return blocked("entry_identity_unavailable", "the identity endpoint could not be reached, so this door is not trusted");
  }
  if (response.status === 404) return { status: "not-entry-origin" };
  if (response.status !== 200) {
    return blocked("entry_identity_unavailable", `the identity endpoint answered ${response.status}, so this door is not trusted`);
  }

  let raw: unknown;
  try {
    raw = await response.json();
  } catch {
    return blocked("entry_identity_invalid", "the identity endpoint did not answer with a JSON document");
  }
  const validated = validateDocument(raw, nonce, expectedHost);
  if (!("document" in validated)) return validated;
  const { document, pin } = validated;

  let signatureResult: boolean | null;
  try {
    signatureResult = deps.verifySignature
      ? await deps.verifySignature({
          document,
          canonicalMessage: canonicalEntryIdentityMessage(document),
          deviceId: document.device_id,
          signatureHex: document.signature,
        })
      : await webCryptoVerify({
          document,
          canonicalMessage: canonicalEntryIdentityMessage(document),
          deviceId: document.device_id,
          signatureHex: document.signature,
        });
  } catch {
    return blocked("entry_identity_invalid", "the signature verifier failed, so this door is not trusted", document.device_id);
  }
  if (signatureResult === false) {
    return blocked("entry_identity_invalid", "the identity document's signature does not verify", document.device_id);
  }
  const signatureVerified = signatureResult === true;

  const storage = deps.storage === undefined ? browserEntryIdentityStorage() : deps.storage;
  if (storage === null) {
    return blocked("entry_identity_unavailable", "this browser refuses the storage the pin lives in", document.device_id);
  }
  const key = entryIdentityPinKey(origin);
  let storedRaw: string | null;
  try {
    storedRaw = storage.getItem(key);
  } catch {
    return blocked("entry_identity_unavailable", "the stored pin could not be read, so this door is not trusted", document.device_id);
  }

  if (storedRaw === null) {
    try {
      storage.setItem(key, JSON.stringify(pin));
    } catch {
      return blocked("entry_identity_unavailable", "the pin could not be stored, so this door is not trusted", document.device_id);
    }
    return { status: "ok", firstVisit: true, signatureVerified, pin, deviceId: pin.device_id };
  }

  const storedPin = parseEntryIdentityPin(storedRaw);
  if (storedPin === null) {
    return blocked("entry_identity_invalid", "the stored pin is corrupt, so this door is not trusted", document.device_id);
  }
  if (storedPin.device_id !== pin.device_id || storedPin.spki_sha256 !== pin.spki_sha256) {
    return blocked(
      "entry_identity_pin_mismatch",
      "this origin now presents a different device identity than the one pinned; do not sign in here until the device id is confirmed against the fleet list",
      document.device_id,
    );
  }
  return { status: "ok", firstVisit: false, signatureVerified, pin, deviceId: pin.device_id };
}
