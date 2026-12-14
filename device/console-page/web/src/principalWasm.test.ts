// Dual-run equivalence for the principal canonical-bytes migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (`principalAssertionMessage` / `holderProofMessage` / `canonicalJson` from
// principal.ts at the migration commit; the recursive oracle refers to itself
// where the original referred to `canonicalJson`). The candidate is the same
// inputs through the wasm-backed exports principal.ts now delegates to (the
// logic.ts seam). Same input must give same bytes — these are the signed and
// hashed bytes, so a single differing code unit is a failed proof. The Rust
// unit tests in device/console-logic run the same tables natively.
//
// Domain note, matching the one production caller (`credentialFor` hashes a
// request body `api.ts` produced with `JSON.parse`): values are JSON values.
// The seam stringifies its input, so a `toJSON`-bearing object or a
// function/symbol-valued member — none of which a parsed JSON body can carry —
// is outside the pinned equivalence, as are circular values and BigInt (both
// throw in the oracle too, with the platform's own error).
import { describe, expect, it } from "vitest";
import {
  canonicalJson,
  holderProofMessage,
  principalAssertionMessage,
  type AssertionClaims,
  type HolderProof,
} from "./principal";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oraclePrincipalAssertionMessage(claims: AssertionClaims): string {
  return [
    "principal-assertion",
    String(claims.v),
    claims.workspace,
    claims.principal,
    claims.role,
    (claims.services ?? []).join(","),
    String(claims.grant_epoch),
    String(claims.issued_at_ms),
    String(claims.expires_at_ms),
    claims.audience,
    claims.policy,
    claims.holder,
    String(claims.allow_destructive),
    claims.nonce
  ].join("\n");
}

function oracleHolderProofMessage(proof: HolderProof): string {
  return [
    "holder-proof",
    String(proof.v),
    proof.assertion_hash,
    proof.nonce,
    String(proof.issued_at_ms),
    proof.target,
    proof.request_hash
  ].join("\n");
}

function oracleCanonicalJson(value: unknown): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? "null";
  if (Array.isArray(value)) return `[${value.map(oracleCanonicalJson).join(",")}]`;
  const object = value as Record<string, unknown>;
  const members = Object.keys(object)
    .filter((key) => object[key] !== undefined)
    .sort()
    .map((key) => `${JSON.stringify(key)}:${oracleCanonicalJson(object[key])}`);
  return `{${members.join(",")}}`;
}

// ── Tables ──────────────────────────────────────────────────────────────────────────────────

const CLAIMS: AssertionClaims[] = [
  {
    v: 1,
    workspace: "ws-main",
    principal: "operator",
    role: "admin",
    services: ["files", "runs", "terminal"],
    grant_epoch: 7,
    issued_at_ms: 1700000000000,
    expires_at_ms: 1700003600000,
    audience: "workspace",
    policy: "policy-v3",
    holder: "ab".repeat(32),
    allow_destructive: true,
    nonce: "0123456789abcdef"
  },
  {
    // `services` absent: the empty line between role and grant_epoch.
    v: 1,
    workspace: "ws",
    principal: "op",
    role: "viewer",
    grant_epoch: 0,
    issued_at_ms: 0,
    expires_at_ms: 1,
    audience: "workspace",
    policy: "p",
    holder: "",
    allow_destructive: false,
    nonce: ""
  },
  {
    // `services` present but empty spells the same empty line.
    v: 0,
    workspace: "",
    principal: "",
    role: "",
    services: [],
    grant_epoch: 0,
    issued_at_ms: 9007199254740991,
    expires_at_ms: 9007199254740991,
    audience: "",
    policy: "",
    holder: "",
    allow_destructive: false,
    nonce: ""
  },
  {
    // JS number spelling: 1e21 is exponential, 1e20 is not.
    v: 2,
    workspace: "wé 😀\nsecond line",
    principal: "op",
    role: "admin",
    services: ["only"],
    grant_epoch: 1e21,
    issued_at_ms: 1e20,
    expires_at_ms: 1e-7,
    audience: "workspace",
    policy: "p",
    holder: "h",
    allow_destructive: true,
    nonce: "n"
  },
  {
    // Runtime-untyped edges the join still decides the same way: a null service
    // element spells empty between the commas.
    v: 1,
    workspace: "ws",
    principal: "op",
    role: "admin",
    services: ["a", null, "b"] as unknown as string[],
    grant_epoch: 1,
    issued_at_ms: 2,
    expires_at_ms: 3,
    audience: "workspace",
    policy: "p",
    holder: "h",
    allow_destructive: false,
    nonce: "n"
  },
  // A claims object with most fields absent at runtime: String(undefined) for the
  // numbered/boolean fields, empty for the joined string fields — both sides.
  { v: 1 } as unknown as AssertionClaims
];

const PROOFS: HolderProof[] = [
  {
    v: 1,
    assertion_hash: "9f".repeat(32),
    nonce: "deadbeef".repeat(4),
    issued_at_ms: 1700000000000,
    target: "page:0123456789abcdef",
    request_hash: "GET\n/fleet\n"
  },
  { v: 0, assertion_hash: "", nonce: "", issued_at_ms: 0, target: "", request_hash: "" },
  {
    v: 1,
    assertion_hash: "h",
    nonce: "n",
    issued_at_ms: 1e21,
    target: "page:é😀",
    request_hash: "r"
  },
  { v: 1 } as unknown as HolderProof
];

const CANONICAL_VALUES: unknown[] = [
  // The pre-existing principal.test.ts expectation.
  { b: [2, 1], a: { d: null, c: true } },
  { z: [{ y: 1, x: [3, { b: 0, a: 0 }] }], a: null },
  {},
  [],
  [[]],
  [[null], [true, false]],
  null,
  true,
  false,
  0,
  -0,
  1.5,
  -42,
  1e21,
  1e20,
  1e-7,
  0.000001,
  9007199254740991,
  123456789,
  "",
  "plain",
  "é😀",
  "quote\" backslash\\ newline\n tab\t control\u0001",
  // Numeric-like keys sort as strings, not numbers.
  { "2": "two", "10": "ten", a: "a", "": "empty-key" },
  // Astral keys sort by UTF-16 code units: 😀 (high surrogate D83D) before U+E000.
  { "\uE000": 1, "😀": 2, a: 3 },
  // Undefined object members are dropped by both spellings.
  { a: undefined, b: 1 },
  // Array holes/undefined/NaN/Infinity all spell null in both.
  [undefined, null, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY],
  undefined,
  Number.NaN,
  Number.POSITIVE_INFINITY,
  { deep: { deeper: { list: [1, { k: "v" }, []] } } }
];

describe("principalAssertionMessage: wasm candidate equals the pre-migration oracle", () => {
  it.each(CLAIMS)("claims case matches byte for byte", (claims) => {
    expect(principalAssertionMessage(claims)).toBe(oraclePrincipalAssertionMessage(claims));
  });
});

describe("holderProofMessage: wasm candidate equals the pre-migration oracle", () => {
  it.each(PROOFS)("proof case matches byte for byte", (proof) => {
    expect(holderProofMessage(proof)).toBe(oracleHolderProofMessage(proof));
  });
});

describe("canonicalJson: wasm candidate equals the pre-migration oracle", () => {
  it.each(CANONICAL_VALUES)("value case matches byte for byte", (value) => {
    expect(canonicalJson(value)).toBe(oracleCanonicalJson(value));
  });

  it("keeps the one expectation principal.test.ts already pinned", () => {
    expect(canonicalJson({ b: [2, 1], a: { d: null, c: true } })).toBe(
      '{"a":{"c":true,"d":null},"b":[2,1]}'
    );
  });
});
