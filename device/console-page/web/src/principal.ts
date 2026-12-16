// The holder-key lifecycle for the console page (C1-6).
//
// A principal assertion is the workspace root's signed statement about who this
// page is. The holder key is the private half that proves the page presenting the
// assertion is the one it was minted for: the assertion carries only the public
// key, every request carries a fresh proof signed by the holder, and the proof is
// bound to the request's method, path and body as well as to the page door. A
// stolen assertion without this key proves nothing.
//
// **NOTHING HERE IS PERSISTED.** The holder key is generated once per page load by
// WebCrypto and lives in memory; the assertion and its hash live beside it. Logout,
// a 401 and `pagehide` all wipe them (`forgetPrincipal`). There is no localStorage,
// sessionStorage, IndexedDB or cookie write anywhere in this module, and there is
// no bearer fallback: a browser without WebCrypto Ed25519 gets a typed refusal the
// page can show, never today's cookie silently pretending to be a principal.
//
// MCP clients are external processes, so their half is guidance rather than code
// here: keep the holder key ephemeral in process memory by default. When
// persistence is genuinely needed, write it through the credential writer as a
// 0600 file (Windows: the launcher's DACL) - never a world-readable path, never a
// shell history, never a log line. The assertion is a short-lived credential and
// is never worth writing to disk: re-mint it instead.

import {
  canonicalJson as canonicalJsonWasm,
  holderProofMessage as holderProofMessageWasm,
  principalAcceptAssertion,
  principalAssertionMessage as principalAssertionMessageWasm,
  principalAssertionStale,
  principalCredentialGate,
} from "./logic";

/// The one header a page request carries its principal credential in.
export const PRINCIPAL_CREDENTIAL_HEADER = "x-summrise-principal-credential";

/// How close to expiry an assertion is treated as stale: re-mint before using it.
///
/// A mint's default TTL is five minutes (`DEFAULT_TTL_MS`), and the device verifier tolerates
/// `CLOCK_SKEW_MS` (five minutes) around both ends of the assertion window. Refreshing only in
/// the last minute keeps a freshly minted assertion reusable across the first four minutes
/// (a refresh skew equal to the TTL makes every fresh assertion stale at once, so every request
/// re-mints), while the verifier's five-minute skew still accepts a credential presented by a
/// page whose clock runs behind. Do not raise this back to the TTL.
export const ASSERTION_REFRESH_SKEW_MS = 60 * 1000;

/// The claims a `PrincipalAssertion v1` carries, as the console mint answers them.
///
/// Only the members the page reads are typed: the page never invents a claim, it
/// forwards the envelope it was given and names the holder key in it.
export type AssertionClaims = {
  v: number;
  workspace: string;
  principal: string;
  role: string;
  services?: string[];
  grant_epoch: number;
  issued_at_ms: number;
  expires_at_ms: number;
  audience: string;
  policy: string;
  holder: string;
  allow_destructive: boolean;
  nonce: string;
};

/// An assertion and the workspace root's signature over its canonical message.
export type AssertionEnvelope = { assertion: AssertionClaims; signature: string };

/// The epoch subkey certificate a mint response may report: the root-signed statement that
/// one epoch's subkey may sign. Public material only - epoch, subkey public key, issue time
/// and the root's signature; the subkey's private half never leaves the control role.
export type SubkeyCertificate = {
  epoch: number;
  public_key: string;
  issued_at_ms: number;
  signature: string;
};

/// The holder's proof that it holds the key the assertion names, bound to one request.
export type HolderProof = {
  v: number;
  assertion_hash: string;
  nonce: string;
  issued_at_ms: number;
  target: string;
  request_hash: string;
};

/// A holder proof and the holder key's signature over its canonical message.
export type ProofEnvelope = { proof: HolderProof; signature: string };

/// Both halves a caller presents: the assertion it was given and the proof it made.
export type PrincipalCredential = {
  assertion: AssertionEnvelope;
  proof: ProofEnvelope;
  /// The certificate that chains the assertion's signature to the root, when the mint
  /// reported one. Absent is the root-signed path, exactly the old credential.
  subkey?: SubkeyCertificate;
};

/// Why the page has no usable holder, or no usable assertion. Closed and fieldless:
/// the page shows one code and one sentence, never key material.
export type HolderRefusalCode =
  | "webcrypto_unavailable"
  | "ed25519_unavailable"
  | "holder_unavailable"
  | "holder_mismatch"
  | "no_assertion"
  | "assertion_expired"
  | "mint_refused";

/// A typed refusal: the visible state a page shows instead of falling back to a bearer.
export type HolderRefusal = {
  kind: "refused";
  code: HolderRefusalCode;
  reason: string;
};

/// A generated holder key: the private half stays in memory, the public half is hex.
export type HolderKey = { kind: "ready"; privateKey: CryptoKey; publicHex: string };

/// The holder's state: absent until the page starts one, ready, or refused.
export type HolderKeyState = { kind: "absent" } | HolderKey | HolderRefusal;

/// What the page may rely on right now.
export type PrincipalState = {
  holder: HolderKeyState;
  assertion: { present: boolean; expiresAtMs: number | null };
  /// The epoch subkey certificate the held assertion was minted with, or null.
  subkey: SubkeyCertificate | null;
};

/// The outcome of asking for a credential for one request.
export type CredentialOutcome =
  | { kind: "credential"; credential: PrincipalCredential }
  /// No holder was ever started: the page is on today's cookie path.
  | { kind: "none" }
  | HolderRefusal;

// ---------------------------------------------------------------------------------------------
// Module state: one holder per page, never persisted.
// ---------------------------------------------------------------------------------------------

let holder: HolderKeyState = { kind: "absent" };
let assertion: AssertionEnvelope | null = null;
let assertionHash: string | null = null;
/// The certificate the mint reported beside the held assertion, if any. Never persisted.
let subkey: SubkeyCertificate | null = null;
/// The page door's id: 16 random bytes, made once per page load and never stored.
let pageId: string | null = null;
/// The generation counter: a key generation that finishes after `forget` is discarded.
let generation = 0;
/// A generation in flight, so two callers share one key rather than making two.
let pendingHolder: Promise<HolderKey | HolderRefusal> | null = null;

const ED25519 = { name: "Ed25519" } as unknown as AlgorithmIdentifier;

function refuse(code: HolderRefusalCode, reason: string): HolderRefusal {
  return { kind: "refused", code, reason };
}

function hex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

function text(value: string): Uint8Array<ArrayBuffer> {
  return new TextEncoder().encode(value);
}

/// WebCrypto's signing surface, or `null` when the runtime has none.
///
/// Feature-detected rather than assumed: jsdom has no `subtle`, an older browser may
/// have it without Ed25519, and either way the answer is a typed refusal.
function subtleCrypto(): SubtleCrypto | null {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle || typeof subtle.generateKey !== "function") return null;
  if (typeof subtle.exportKey !== "function" || typeof subtle.sign !== "function") return null;
  return subtle;
}

function randomHex(bytes: number): string {
  const buffer = new Uint8Array(bytes);
  globalThis.crypto.getRandomValues(buffer);
  return hex(buffer);
}

/// The holder's state right now, without generating anything.
export function holderState(): HolderKeyState {
  return holder;
}

/// What the page may rely on right now.
export function principalState(): PrincipalState {
  return {
    holder,
    assertion: {
      present: assertion !== null,
      expiresAtMs: assertion?.assertion.expires_at_ms ?? null
    },
    subkey
  };
}

/// Whether the held assertion is close enough to expiry to be re-minted first.
export function assertionStale(now = Date.now()): boolean {
  // The window arithmetic is the wasm's; only the held expiry crosses.
  return principalAssertionStale(assertion?.assertion.expires_at_ms ?? null, now, ASSERTION_REFRESH_SKEW_MS);
}

/// Wipe the holder key, the assertion and the page id.
///
/// Called on logout, on a 401 and on `pagehide`. Bumping the generation makes an
/// in-flight `ensureHolder` discard its result instead of resurrecting a key the
/// page just dropped.
export function forgetPrincipal(): void {
  generation += 1;
  holder = { kind: "absent" };
  assertion = null;
  assertionHash = null;
  subkey = null;
  pageId = null;
  pendingHolder = null;
}

/// Generate the holder key once, or answer the cached one.
///
/// Concurrent callers share one generation, and a caller after `forgetPrincipal`
/// never receives the pre-forget key. A runtime without WebCrypto Ed25519 is a
/// typed refusal, not a bearer.
export function ensureHolder(): Promise<HolderKey | HolderRefusal> {
  if (holder.kind !== "absent") return Promise.resolve(holder);
  if (pendingHolder) return pendingHolder;
  const startedAt = generation;
  const pending = (async (): Promise<HolderKey | HolderRefusal> => {
    const subtle = subtleCrypto();
    if (!subtle) {
      return refuse(
        "webcrypto_unavailable",
        "this browser has no WebCrypto signing surface, so no holder key can be made"
      );
    }
    try {
      // Extractable only because the public half must be exported: the private key
      // is never exported and never leaves this module's memory.
      const pair = (await subtle.generateKey(ED25519, true, ["sign", "verify"])) as CryptoKeyPair;
      const raw = await subtle.exportKey("raw", pair.publicKey);
      const publicHex = hex(new Uint8Array(raw));
      if (startedAt !== generation) {
        return refuse("holder_unavailable", "the holder key was discarded before it was made");
      }
      return { kind: "ready", privateKey: pair.privateKey, publicHex } as HolderKey;
    } catch {
      return refuse(
        "ed25519_unavailable",
        "this browser's WebCrypto cannot generate an Ed25519 key"
      );
    }
  })();
  pendingHolder = pending;
  void pending.then((state) => {
    if (startedAt !== generation) return;
    holder = state;
    pendingHolder = null;
  });
  return pending;
}

/// Drop the current holder key and assertion and make a new key.
///
/// Rotation is a client decision: the old assertion names the old holder and can
/// never satisfy a proof from the new key, so it is wiped with it and the page
/// re-mints.
export async function rotateHolder(): Promise<HolderKeyState> {
  forgetPrincipal();
  return ensureHolder();
}

// ---------------------------------------------------------------------------------------------
// The signed messages: mirror the Rust canonical functions byte for byte.
// ---------------------------------------------------------------------------------------------

/// The exact bytes the workspace root signs for an assertion (Rust
/// `PrincipalAssertion::canonical_message`): one field per line, no trailing newline.
///
/// The join is decided in Rust (`device/console-logic`, through the `logic.ts` seam); this
/// shell keeps only the typed claims it was handed.
export function principalAssertionMessage(claims: AssertionClaims): string {
  return principalAssertionMessageWasm(claims);
}

/// The exact bytes the holder key signs for a proof (Rust
/// `HolderProof::canonical_message`).
export function holderProofMessage(proof: HolderProof): string {
  return holderProofMessageWasm(proof);
}

/// The canonical JSON both ends of a holder proof hash.
///
/// Object keys sort, arrays keep their order, no whitespace is written, and scalars
/// use `JSON.stringify`'s spelling. It mirrors the Rust `canonical_json`; the two
/// must agree or every proof fails verification. The sorting/spelling decision is
/// Rust's; this shell forwards the value as JSON text (its domain is JSON values —
/// `credentialFor` hashes a body `JSON.parse` produced).
export function canonicalJson(value: unknown): string {
  return canonicalJsonWasm(value);
}

async function sha256Hex(value: string): Promise<string> {
  const subtle = subtleCrypto();
  if (!subtle) throw new Error("no sha256 without WebCrypto");
  return hex(new Uint8Array(await subtle.digest("SHA-256", text(value))));
}

/// `sha256(assertion canonical message || "\n" || assertion signature hex)`.
export async function assertionHashHex(envelope: AssertionEnvelope): Promise<string> {
  return sha256Hex(`${principalAssertionMessage(envelope.assertion)}\n${envelope.signature}`);
}

// ---------------------------------------------------------------------------------------------
// Assertion acceptance and per-request proofs.
// ---------------------------------------------------------------------------------------------

/// The page door's id, made once: 16 random bytes, never persisted.
function pageTarget(): string {
  pageId ??= randomHex(16);
  return `page:${pageId}`;
}

/// Keep a freshly minted assertion, but only for the holder this page actually has.
///
/// The console signs the holder key the mint request named; if that is not this
/// page's key the assertion can never be proven, so it is refused instead of kept.
export async function acceptAssertion(
  envelope: AssertionEnvelope,
  certificate: SubkeyCertificate | null = null
): Promise<HolderRefusal | null> {
  // The chain (ready holder, named holder, unexpired window) is the wasm's decision.
  const decision = principalAcceptAssertion(
    holder.kind === "ready",
    holder.kind === "ready" ? holder.publicHex : "",
    envelope.assertion?.holder ?? null,
    envelope.assertion?.expires_at_ms ?? null,
    Date.now()
  );
  if (decision.kind === "refused") {
    // The wasm's codes are exactly HolderRefusalCode's closed set.
    return { kind: "refused", code: decision.code as HolderRefusalCode, reason: decision.reason };
  }
  assertion = envelope;
  assertionHash = await assertionHashHex(envelope);
  subkey = certificate;
  return null;
}

/// Build the credential for one request, or answer a typed state.
///
/// `none` means no holder was ever started (today's cookie path). Nothing is
/// minted here: an absent or expired assertion is refused, and the caller re-mints.
export async function credentialFor(request: {
  method: string;
  path: string;
  body?: unknown;
}): Promise<CredentialOutcome> {
  // The state gate is the wasm's decision; the shell still owns the state writes it asks for.
  const gate = principalCredentialGate(
    holder.kind,
    assertion !== null && assertionHash !== null,
    assertion?.assertion.expires_at_ms ?? null,
    Date.now()
  );
  if (gate.kind === "holder_refused") return holder as HolderRefusal;
  if (gate.kind === "none") return { kind: "none" };
  if (gate.kind === "refused") {
    if (gate.clear) {
      assertion = null;
      assertionHash = null;
    }
    return refuse(gate.code as HolderRefusalCode, gate.reason);
  }
  // `proceed` is only answered for a ready holder with a present, unexpired assertion. This
  // guard restates that for the type system; the old code's own checks already returned here.
  if (holder.kind !== "ready" || assertion === null || assertionHash === null) {
    return refuse("no_assertion", "the page has a holder key but no assertion to present");
  }
  const proof: HolderProof = {
    v: 1,
    assertion_hash: assertionHash,
    nonce: randomHex(16),
    issued_at_ms: Date.now(),
    target: pageTarget(),
    request_hash: await sha256Hex(
      `${request.method}\n${request.path}\n${
        request.body === undefined ? "" : canonicalJson(request.body)
      }`
    )
  };
  const subtle = subtleCrypto();
  if (!subtle) {
    return refuse("webcrypto_unavailable", "the WebCrypto signing surface disappeared");
  }
  try {
    const signature = await subtle.sign(
      ED25519,
      holder.privateKey,
      text(holderProofMessage(proof))
    );
    return {
      kind: "credential",
      credential: {
        assertion,
        proof: { proof, signature: hex(new Uint8Array(signature)) },
        ...(subkey === null ? {} : { subkey })
      }
    };
  } catch {
    return refuse("ed25519_unavailable", "the holder key could not sign the proof");
  }
}

// The page's memory ends with the page: wipe on hide (a bfcache restore starts clean,
// and a page that never comes back leaves no key behind).
if (typeof window !== "undefined" && typeof window.addEventListener === "function") {
  window.addEventListener("pagehide", () => forgetPrincipal());
}
