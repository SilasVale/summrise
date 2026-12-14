// Dual-run equivalence for the entry-identity migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (validateDocument / normalizeHost / parseEntryIdentityPin /
// canonicalEntryIdentityMessage / the nonce regex / the signature+TOFU segment
// of checkEntryIdentity) at the migration commit. The candidate is the same
// inputs through the wasm-backed exports (entryIdentity.ts + the logic.ts
// seam). Same input must give same output — status, code, sentence, deviceId,
// pin, document and canonical bytes — over the existing cases and the
// boundaries between them. The Rust unit tests in device/console-logic run the
// identical tables natively.
import { describe, expect, it } from "vitest";
import {
  canonicalEntryIdentityMessage,
  entryIdentityPinKey,
  parseEntryIdentityPin,
  type EntryIdentityDocument,
  type EntryIdentityPin,
  type EntryIdentityVerdict,
} from "./entryIdentity";
import {
  entryIdentityNonceDecision,
  entryIdentityNormalizeHost,
  entryIdentityPinDecision,
  entryIdentitySignatureDecision,
  entryIdentityValidateDocument,
} from "./logic";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

const ENTRY_IDENTITY_SCHEMA = "entry.identity.v1";
const HEX64 = /^[0-9a-f]{64}$/;
const HEX128 = /^[0-9a-f]{128}$/;

function oracleBlocked(code: string, sentence: string, deviceId: string | null = null) {
  return { status: "blocked" as const, code, message: `${code}: ${sentence}`, deviceId };
}

function oracleNormalizeHost(value: string): string {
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

function oracleParsePin(raw: string | null | undefined): EntryIdentityPin | null {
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

function oracleCanonical(document: EntryIdentityDocument): string {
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

type OracleValidated =
  | { ok: true; document: EntryIdentityDocument; pin: EntryIdentityPin; canonicalMessage: string }
  | { ok: false; blocked: ReturnType<typeof oracleBlocked> };

function oracleValidate(raw: unknown, expectedNonce: string, expectedHost: string): OracleValidated {
  const invalid = (sentence: string, deviceId: string | null = null) =>
    ({ ok: false as const, blocked: oracleBlocked("entry_identity_invalid", sentence, deviceId) });
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) {
    return invalid("the identity document is not an object");
  }
  const candidate = raw as Record<string, unknown>;
  const deviceId =
    typeof candidate.device_id === "string" && HEX64.test(candidate.device_id) ? candidate.device_id : null;
  if (candidate.schema !== ENTRY_IDENTITY_SCHEMA)
    return invalid("the identity document schema is not entry.identity.v1", deviceId);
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
  if (oracleNormalizeHost(candidate.host) !== expectedHost) {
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
    ok: true,
    document,
    pin: { device_id: deviceId, spki_sha256: mode === "direct" ? (spki as string) : null },
    canonicalMessage: oracleCanonical(document),
  };
}

function oracleNonceDecision(nonce: string) {
  return /^[0-9a-f]{32,128}$/.test(nonce)
    ? { ok: true, blocked: null }
    : {
        ok: false,
        blocked: oracleBlocked(
          "entry_identity_invalid",
          "the request nonce is not 32 to 128 lowercase hex characters",
        ),
      };
}

function oracleSignatureDecision(outcome: "verified" | "rejected" | "unavailable" | "failed", deviceId: string) {
  if (outcome === "rejected") {
    return {
      blocked: oracleBlocked("entry_identity_invalid", "the identity document's signature does not verify", deviceId),
      signatureVerified: false,
    };
  }
  if (outcome === "failed") {
    return {
      blocked: oracleBlocked(
        "entry_identity_invalid",
        "the signature verifier failed, so this door is not trusted",
        deviceId,
      ),
      signatureVerified: false,
    };
  }
  return { blocked: null, signatureVerified: outcome === "verified" };
}

function oraclePinDecision(storedRaw: string | null, deviceId: string, spkiSha256: string | null) {
  if (storedRaw === null) return { kind: "store" as const, blocked: null };
  const storedPin = oracleParsePin(storedRaw);
  if (storedPin === null) {
    return {
      kind: "blocked" as const,
      blocked: oracleBlocked(
        "entry_identity_invalid",
        "the stored pin is corrupt, so this door is not trusted",
        deviceId,
      ),
    };
  }
  if (storedPin.device_id !== deviceId || storedPin.spki_sha256 !== spkiSha256) {
    return {
      kind: "blocked" as const,
      blocked: oracleBlocked(
        "entry_identity_pin_mismatch",
        "this origin now presents a different device identity than the one pinned; do not sign in here until the device id is confirmed against the fleet list",
        deviceId,
      ),
    };
  }
  return { kind: "ok" as const, blocked: null };
}

// ── Fixtures ─────────────────────────────────────────────────────────────────────────────────

const DEVICE = "0123456789abcdef".repeat(4);
const SPKI = "a".repeat(64);
const SIGNATURE = "b".repeat(128);
const NONCE = "ab".repeat(16);
const HOST = "door.example";
const ISSUED = 1_765_000_000_000;

function validDirect(): Record<string, unknown> {
  return {
    schema: "entry.identity.v1",
    device_id: DEVICE,
    tls: { mode: "direct", spki_sha256: SPKI },
    host: HOST,
    nonce: NONCE,
    issued_at_ms: ISSUED,
    signature: SIGNATURE,
  };
}

function validProxy(): Record<string, unknown> {
  return { ...validDirect(), tls: { mode: "proxy", spki_sha256: null } };
}

function candidateValidate(raw: unknown, expectedNonce: string, expectedHost: string) {
  // The exact shell expression entryIdentity.ts feeds the wasm.
  return entryIdentityValidateDocument(JSON.stringify(raw) ?? "null", expectedNonce, expectedHost);
}

describe("dual-run: document validation (oracle vs wasm)", () => {
  const cases: Array<{ name: string; raw: unknown }> = [
    { name: "valid direct", raw: validDirect() },
    { name: "valid proxy", raw: validProxy() },
    { name: "valid with an extra field", raw: { ...validDirect(), extra: 1 } },
    { name: "valid ported uppercase host", raw: { ...validDirect(), host: "Door.Example:443" } },
    { name: "valid issued 0", raw: { ...validDirect(), issued_at_ms: 0 } },
    { name: "valid issued max safe", raw: { ...validDirect(), issued_at_ms: 9_007_199_254_740_991 } },
    { name: "valid issued 1.0", raw: { ...validDirect(), issued_at_ms: 1.0 } },
    { name: "not an object: null", raw: null },
    { name: "not an object: array", raw: [1, 2] },
    { name: "not an object: string", raw: "x" },
    { name: "not an object: number", raw: 42 },
    { name: "not an object: undefined", raw: undefined },
    { name: "empty object", raw: {} },
    { name: "wrong schema, valid device", raw: { ...validDirect(), schema: "entry.identity.v2" } },
    {
      name: "wrong schema and device",
      raw: { ...validDirect(), schema: "nope", device_id: "ZZ" },
    },
    { name: "device uppercase", raw: { ...validDirect(), device_id: "A".repeat(64) } },
    { name: "device 63 chars", raw: { ...validDirect(), device_id: "a".repeat(63) } },
    { name: "device numeric", raw: { ...validDirect(), device_id: 123 } },
    { name: "tls null", raw: { ...validDirect(), tls: null } },
    { name: "tls array", raw: { ...validDirect(), tls: [1] } },
    { name: "tls missing", raw: (() => { const d = validDirect(); delete d.tls; return d; })() },
    {
      name: "mode uppercase",
      raw: { ...validDirect(), tls: { mode: "DIRECT", spki_sha256: SPKI } },
    },
    {
      name: "mode missing",
      raw: { ...validDirect(), tls: { spki_sha256: SPKI } },
    },
    {
      name: "direct spki null",
      raw: { ...validDirect(), tls: { mode: "direct", spki_sha256: null } },
    },
    {
      name: "direct spki uppercase",
      raw: { ...validDirect(), tls: { mode: "direct", spki_sha256: "A".repeat(64) } },
    },
    {
      name: "direct spki missing",
      raw: { ...validDirect(), tls: { mode: "direct" } },
    },
    {
      name: "proxy spki present",
      raw: { ...validDirect(), tls: { mode: "proxy", spki_sha256: SPKI } },
    },
    {
      name: "proxy spki missing",
      raw: { ...validDirect(), tls: { mode: "proxy" } },
    },
    { name: "host empty", raw: { ...validDirect(), host: "" } },
    { name: "host whitespace", raw: { ...validDirect(), host: " \t" } },
    { name: "host numeric", raw: { ...validDirect(), host: 443 } },
    { name: "host missing", raw: (() => { const d = validDirect(); delete d.host; return d; })() },
    { name: "host other origin", raw: { ...validDirect(), host: "other.example" } },
    { name: "nonce mismatch", raw: { ...validDirect(), nonce: "cd".repeat(16) } },
    { name: "nonce numeric", raw: { ...validDirect(), nonce: 42 } },
    { name: "issued negative", raw: { ...validDirect(), issued_at_ms: -1 } },
    { name: "issued fractional", raw: { ...validDirect(), issued_at_ms: 1.5 } },
    { name: "issued string", raw: { ...validDirect(), issued_at_ms: String(ISSUED) } },
    { name: "issued unsafe integer", raw: { ...validDirect(), issued_at_ms: 9_007_199_254_740_992 } },
    {
      name: "issued missing",
      raw: (() => { const d = validDirect(); delete d.issued_at_ms; return d; })(),
    },
    { name: "signature 127", raw: { ...validDirect(), signature: "b".repeat(127) } },
    { name: "signature uppercase", raw: { ...validDirect(), signature: "B".repeat(128) } },
    { name: "signature numeric", raw: { ...validDirect(), signature: 42 } },
    {
      name: "mode defect beats host defect",
      raw: { ...validDirect(), tls: { mode: "bogus", spki_sha256: SPKI }, host: "other.example" },
    },
    {
      name: "nonce defect beats issued defect",
      raw: { ...validDirect(), nonce: "cd".repeat(16), issued_at_ms: -1 },
    },
  ];

  for (const { name, raw } of cases) {
    it(name, () => {
      expect(candidateValidate(raw, NONCE, HOST)).toEqual(oracleValidate(raw, NONCE, HOST));
    });
  }

  it("IPv6 expected host matches a bracketed ported presented host", () => {
    const raw = { ...validDirect(), host: "[2001:DB8::1]:443" };
    expect(candidateValidate(raw, NONCE, "2001:db8::1")).toEqual(oracleValidate(raw, NONCE, "2001:db8::1"));
  });
});

describe("dual-run: host normalization (oracle vs wasm)", () => {
  const inputs = [
    "door.example",
    "DOOR.Example",
    "  door.example\t",
    "door.example:443",
    "door.example:0",
    "door.example:",
    "door.example:abc",
    ":8080",
    "[::1]",
    "[::1]:9000",
    "::1",
    "[2001:DB8::1]:443",
    "[::1",
    "[]",
    " door.example﻿",
  ];
  for (const input of inputs) {
    it(JSON.stringify(input), () => {
      expect(entryIdentityNormalizeHost(input)).toBe(oracleNormalizeHost(input));
    });
  }
});

describe("dual-run: pin parsing and key (oracle vs wasm-backed exports)", () => {
  const raws: Array<string | null | undefined> = [
    null,
    undefined,
    "",
    " ",
    "not json",
    "null",
    "[]",
    "123",
    "{}",
    JSON.stringify({ device_id: DEVICE, spki_sha256: SPKI }),
    JSON.stringify({ device_id: DEVICE, spki_sha256: null }),
    JSON.stringify({ device_id: DEVICE, spki_sha256: null, note: "x" }),
    JSON.stringify({ device_id: "A".repeat(64), spki_sha256: null }),
    JSON.stringify({ device_id: "a".repeat(63), spki_sha256: null }),
    JSON.stringify({ device_id: DEVICE, spki_sha256: "A".repeat(64) }),
    JSON.stringify({ device_id: DEVICE, spki_sha256: 123 }),
    JSON.stringify({ device_id: DEVICE }),
    JSON.stringify({ device_id: 123, spki_sha256: null }),
  ];
  for (const raw of raws) {
    it(JSON.stringify(raw) ?? "undefined", () => {
      expect(parseEntryIdentityPin(raw)).toEqual(oracleParsePin(raw));
    });
  }

  it("pin key is the origin-scoped storage key", () => {
    for (const origin of ["https://a.example", "https://b.example", ""]) {
      expect(entryIdentityPinKey(origin)).toBe(`summrise.entryIdentity.pin:${origin}`);
    }
  });
});

describe("dual-run: canonical message (oracle vs wasm-backed export)", () => {
  it("direct and proxy documents join identically", () => {
    const direct: EntryIdentityDocument = {
      schema: "entry.identity.v1",
      device_id: DEVICE,
      tls: { mode: "direct", spki_sha256: SPKI },
      host: HOST,
      nonce: NONCE,
      issued_at_ms: ISSUED,
      signature: SIGNATURE,
    };
    const proxy: EntryIdentityDocument = { ...direct, tls: { mode: "proxy", spki_sha256: null } };
    expect(canonicalEntryIdentityMessage(direct)).toBe(oracleCanonical(direct));
    expect(canonicalEntryIdentityMessage(proxy)).toBe(oracleCanonical(proxy));
    expect(canonicalEntryIdentityMessage({ ...direct, issued_at_ms: 0 })).toBe(
      oracleCanonical({ ...direct, issued_at_ms: 0 }),
    );
  });
});

describe("dual-run: nonce, signature and TOFU decisions (oracle vs wasm)", () => {
  for (const nonce of ["a".repeat(31), "a".repeat(32), "a".repeat(128), "a".repeat(129), "A".repeat(32), "g".repeat(32), ""]) {
    it(`nonce ${JSON.stringify(nonce.slice(0, 8))}…len=${nonce.length}`, () => {
      expect(entryIdentityNonceDecision(nonce)).toEqual(oracleNonceDecision(nonce));
    });
  }

  for (const outcome of ["verified", "rejected", "unavailable", "failed"] as const) {
    it(`signature ${outcome}`, () => {
      expect(entryIdentitySignatureDecision(outcome, DEVICE)).toEqual(oracleSignatureDecision(outcome, DEVICE));
    });
  }

  const storedDirect = JSON.stringify({ device_id: DEVICE, spki_sha256: SPKI });
  const storedProxy = JSON.stringify({ device_id: DEVICE, spki_sha256: null });
  const storedOtherDevice = JSON.stringify({ device_id: "c".repeat(64), spki_sha256: SPKI });
  const storedOtherSpki = JSON.stringify({ device_id: DEVICE, spki_sha256: "b".repeat(64) });
  const pinCases: Array<{ name: string; stored: string | null; spki: string | null }> = [
    { name: "first visit stores", stored: null, spki: SPKI },
    { name: "direct match", stored: storedDirect, spki: SPKI },
    { name: "proxy match", stored: storedProxy, spki: null },
    { name: "device mismatch", stored: storedOtherDevice, spki: SPKI },
    { name: "spki mismatch", stored: storedOtherSpki, spki: SPKI },
    { name: "null-vs-string spki mismatch", stored: storedProxy, spki: SPKI },
    { name: "string-vs-null spki mismatch", stored: storedDirect, spki: null },
    { name: "corrupt garbage", stored: "garbage", spki: SPKI },
    { name: "corrupt empty", stored: "", spki: SPKI },
    { name: "corrupt wrong shape", stored: "{}", spki: SPKI },
  ];
  for (const { name, stored, spki } of pinCases) {
    it(`pin decision: ${name}`, () => {
      const expected = oraclePinDecision(stored, DEVICE, spki);
      const candidate = entryIdentityPinDecision(stored, DEVICE, spki);
      expect(candidate).toEqual(expected);
      // The wasm blocked shape is exactly the verdict shape checkEntryIdentity returns.
      if (candidate.blocked !== null) {
        const verdict: EntryIdentityVerdict = {
          status: "blocked",
          code: candidate.blocked.code as "entry_identity_pin_mismatch",
          message: candidate.blocked.message,
          deviceId: candidate.blocked.deviceId,
        };
        expect(verdict.message).toContain(candidate.blocked.code);
      }
    });
  }
});
