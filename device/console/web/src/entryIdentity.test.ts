// The page-side entry identity pin (brief C3-7, web half).
//
// The document under test is the landed C3-1 wire shape (`entry.identity.v1`): the device signs
// the newline-joined canonical message with its Ed25519 identity, and `device_id` IS that public
// key (64 lowercase hex), so WebCrypto can verify the signature from the document itself. These
// tests sign with a real WebCrypto keypair and build the canonical message from the brief's
// literal field order, so a wrong order in the module cannot agree with itself.
import { describe, expect, it } from "vitest";
import {
  checkEntryIdentity,
  entryIdentityPinKey,
  parseEntryIdentityPin,
  type EntryIdentityDeps,
  type EntryIdentityDocument,
  type EntryIdentityPin,
} from "./entryIdentity";

const ORIGIN = "https://door.example";
const HOST = "door.example";
const SPKI = "a".repeat(64);
const SPKI_CHANGED = "b".repeat(64);
const NONCE = "ab".repeat(16);
const ISSUED_AT_MS = 1_765_000_000_000;

function hex(bytes: Uint8Array): string {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

function memoryStorage(initial?: Record<string, string>) {
  const map = new Map(Object.entries(initial ?? {}));
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
    map,
  };
}

interface FixtureKey {
  deviceId: string;
  sign: (message: string) => Promise<string>;
}

async function fixtureKey(): Promise<FixtureKey> {
  const subtle = globalThis.crypto.subtle;
  const pair = (await subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const raw = new Uint8Array(await subtle.exportKey("raw", pair.publicKey));
  return {
    deviceId: hex(raw),
    sign: async (message) =>
      hex(new Uint8Array(await subtle.sign("Ed25519", pair.privateKey, new TextEncoder().encode(message)))),
  };
}

function canonical(args: {
  deviceId: string;
  mode: string;
  spkiSha256: string | null;
  host: string;
  nonce: string;
  issuedAtMs: number;
}): string {
  return [
    "entry.identity.v1",
    args.deviceId,
    args.mode,
    args.spkiSha256 ?? "",
    args.host,
    args.nonce,
    String(args.issuedAtMs),
  ].join("\n");
}

async function signedDoc(
  key: FixtureKey,
  over: Partial<{ mode: string; spkiSha256: string | null; nonce: string; host: string }> = {},
): Promise<EntryIdentityDocument> {
  const mode = over.mode ?? "direct";
  const spkiSha256 = mode === "direct" ? (over.spkiSha256 ?? SPKI) : null;
  const nonce = over.nonce ?? NONCE;
  const host = over.host ?? HOST;
  const message = canonical({ deviceId: key.deviceId, mode, spkiSha256, host, nonce, issuedAtMs: ISSUED_AT_MS });
  return {
    schema: "entry.identity.v1",
    device_id: key.deviceId,
    tls: { mode, spki_sha256: spkiSha256 },
    host,
    nonce,
    issued_at_ms: ISSUED_AT_MS,
    signature: await key.sign(message),
  };
}

function fakeFetch(doc: unknown, status = 200) {
  return async () =>
    ({ status, json: async () => doc }) as Response;
}

function deps(over: Partial<EntryIdentityDeps>): EntryIdentityDeps {
  return { origin: ORIGIN, nonce: NONCE, ...over };
}

describe("checkEntryIdentity", () => {
  it("pins on first visit (TOFU) and reports the device id for comparison", async () => {
    const key = await fixtureKey();
    const storage = memoryStorage();
    const verdict = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch(await signedDoc(key)) as typeof fetch }),
    );
    expect(verdict.status).toBe("ok");
    if (verdict.status !== "ok") throw new Error("unreachable");
    expect(verdict.firstVisit).toBe(true);
    expect(verdict.signatureVerified).toBe(true);
    expect(verdict.pin).toEqual({ device_id: key.deviceId, spki_sha256: SPKI });
    expect(parseEntryIdentityPin(storage.map.get(entryIdentityPinKey(ORIGIN)) ?? null)).toEqual(verdict.pin);
  });

  it("allows a matching identity without blocking", async () => {
    const key = await fixtureKey();
    const pin: EntryIdentityPin = { device_id: key.deviceId, spki_sha256: SPKI };
    const storage = memoryStorage({ [entryIdentityPinKey(ORIGIN)]: JSON.stringify(pin) });
    const verdict = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch(await signedDoc(key)) as typeof fetch }),
    );
    expect(verdict).toMatchObject({ status: "ok", firstVisit: false, signatureVerified: true });
  });

  it("blocks when the device id changed under the same origin", async () => {
    const pinned = await fixtureKey();
    const impostor = await fixtureKey();
    const pin: EntryIdentityPin = { device_id: pinned.deviceId, spki_sha256: SPKI };
    const storage = memoryStorage({ [entryIdentityPinKey(ORIGIN)]: JSON.stringify(pin) });
    const verdict = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch(await signedDoc(impostor)) as typeof fetch }),
    );
    expect(verdict).toMatchObject({ status: "blocked", code: "entry_identity_pin_mismatch" });
    if (verdict.status !== "blocked") throw new Error("unreachable");
    expect(verdict.deviceId).toBe(impostor.deviceId);
    expect(verdict.message).toContain("entry_identity_pin_mismatch");
  });

  it("blocks when the SPKI changed under the same device id", async () => {
    const key = await fixtureKey();
    const pin: EntryIdentityPin = { device_id: key.deviceId, spki_sha256: SPKI };
    const storage = memoryStorage({ [entryIdentityPinKey(ORIGIN)]: JSON.stringify(pin) });
    const verdict = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch(await signedDoc(key, { spkiSha256: SPKI_CHANGED })) as typeof fetch }),
    );
    expect(verdict).toMatchObject({ status: "blocked", code: "entry_identity_pin_mismatch" });
  });

  it("blocks on an invalid signature even when the pin would match", async () => {
    const key = await fixtureKey();
    const pin: EntryIdentityPin = { device_id: key.deviceId, spki_sha256: SPKI };
    const storage = memoryStorage({ [entryIdentityPinKey(ORIGIN)]: JSON.stringify(pin) });
    const doc = await signedDoc(key);
    doc.signature = "00".repeat(64);
    const verdict = await checkEntryIdentity(deps({ storage, fetchFn: fakeFetch(doc) as typeof fetch }));
    expect(verdict).toMatchObject({ status: "blocked", code: "entry_identity_invalid" });
  });

  it("blocks by default when the identity endpoint is unreachable", async () => {
    const storage = memoryStorage();
    const verdict = await checkEntryIdentity(
      deps({
        storage,
        fetchFn: (async () => {
          throw new TypeError("network down");
        }) as typeof fetch,
      }),
    );
    expect(verdict).toMatchObject({ status: "blocked", code: "entry_identity_unavailable" });
    expect(storage.map.size).toBe(0);
  });

  it("blocks on a non-200 document status other than an absent route", async () => {
    const storage = memoryStorage();
    const verdict = await checkEntryIdentity(deps({ storage, fetchFn: fakeFetch({}, 503) as typeof fetch }));
    expect(verdict).toMatchObject({ status: "blocked", code: "entry_identity_unavailable" });
  });

  it("treats a 404 (no identity route on this origin) as not an entry origin", async () => {
    // The loopback console refuses/never had `/entry/identity`; a page served there is not a
    // device door, so the pin check does not apply. A door that is up answers the route.
    const storage = memoryStorage();
    const verdict = await checkEntryIdentity(deps({ storage, fetchFn: fakeFetch({}, 404) as typeof fetch }));
    expect(verdict.status).toBe("not-entry-origin");
    expect(storage.map.size).toBe(0);
  });

  it("blocks when the document is missing its required fields", async () => {
    const storage = memoryStorage();
    const verdict = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch({ schema: "entry.identity.v1" }) as typeof fetch }),
    );
    expect(verdict).toMatchObject({ status: "blocked", code: "entry_identity_invalid" });
  });

  it("blocks when the nonce echo does not match the request nonce", async () => {
    const key = await fixtureKey();
    const storage = memoryStorage();
    const verdict = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch(await signedDoc(key, { nonce: "cd".repeat(16) })) as typeof fetch }),
    );
    expect(verdict).toMatchObject({ status: "blocked", code: "entry_identity_invalid" });
  });

  it("pins only the device id in proxy mode and still blocks a changed device id", async () => {
    const key = await fixtureKey();
    const impostor = await fixtureKey();
    const storage = memoryStorage();
    const first = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch(await signedDoc(key, { mode: "proxy" })) as typeof fetch }),
    );
    expect(first).toMatchObject({ status: "ok", firstVisit: true });
    if (first.status !== "ok") throw new Error("unreachable");
    expect(first.pin).toEqual({ device_id: key.deviceId, spki_sha256: null });

    const second = await checkEntryIdentity(
      deps({ storage, fetchFn: fakeFetch(await signedDoc(impostor, { mode: "proxy" })) as typeof fetch }),
    );
    expect(second).toMatchObject({ status: "blocked", code: "entry_identity_pin_mismatch" });
  });

  it("proceeds unverified (documented residual) only when no signature verifier is available", async () => {
    const key = await fixtureKey();
    const storage = memoryStorage();
    const verdict = await checkEntryIdentity(
      deps({
        storage,
        fetchFn: fakeFetch(await signedDoc(key)) as typeof fetch,
        verifySignature: async () => null,
      }),
    );
    expect(verdict).toMatchObject({ status: "ok", firstVisit: true, signatureVerified: false });
  });
});

describe("entryIdentityPinKey", () => {
  it("is scoped per origin", () => {
    expect(entryIdentityPinKey("https://a.example")).not.toBe(entryIdentityPinKey("https://b.example"));
    expect(entryIdentityPinKey("https://a.example")).toContain("https://a.example");
  });
});
