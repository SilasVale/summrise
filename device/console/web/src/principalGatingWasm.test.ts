// THE ORACLE FOR THE PRINCIPAL GATING MIGRATION.
//
// `principal.ts`'s gating decisions now come from wasm (`principal_*` in device/console-logic).
// This file keeps the pre-migration TypeScript verbatim as the oracle and asserts the migrated
// seam answers exactly the same over a matrix of states. The oracle is a copy on purpose: it must
// not import the code it judges, and it outlives the deleted originals.
import { describe, expect, it } from "vitest";
import {
  principalAcceptAssertion,
  principalAssertionStale,
  principalCredentialGate,
  type PrincipalAcceptDecision,
  type PrincipalCredentialGate
} from "./logic";

const SKEW_MS = 5 * 60 * 1000;

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

function oracleAssertionStale(expires: number | undefined, now: number): boolean {
  return expires !== undefined && now >= expires - SKEW_MS;
}

function oracleAcceptAssertion(
  holderReady: boolean,
  holderPublicHex: string,
  envelopeHolder: string | undefined,
  expiresAtMs: number | undefined,
  now: number
): PrincipalAcceptDecision {
  if (!holderReady) {
    return { kind: "refused", code: "holder_mismatch", reason: "the page has no holder key to match the assertion against" };
  }
  if (envelopeHolder !== holderPublicHex) {
    return { kind: "refused", code: "holder_mismatch", reason: "the assertion names a different holder key" };
  }
  if (now >= (expiresAtMs as number)) {
    return { kind: "refused", code: "assertion_expired", reason: "the console answered with an assertion that has expired" };
  }
  return { kind: "ok" };
}

function oracleCredentialGate(
  holderKind: string,
  assertionPresent: boolean,
  expiresAtMs: number | undefined,
  now: number
): PrincipalCredentialGate {
  if (holderKind === "refused") return { kind: "holder_refused" };
  if (holderKind === "absent") return { kind: "none" };
  if (!assertionPresent) {
    return { kind: "refused", code: "no_assertion", reason: "the page has a holder key but no assertion to present", clear: false };
  }
  if (now >= (expiresAtMs as number)) {
    return { kind: "refused", code: "assertion_expired", reason: "the assertion expired; the page must ask for another", clear: true };
  }
  return { kind: "proceed" };
}

// ── The matrix ─────────────────────────────────────────────────────────────────────────────

describe("the wasm principal gating matches the pre-migration TypeScript", () => {
  it.each([
    [undefined, 0],
    [undefined, 1_000_000],
    [0, 0],
    [300_000, 0],
    [300_000, 1],
    [300_001, 1],
    [1_000_000, 699_999],
    [1_000_000, 700_000],
    [1_000_000, 1_000_001]
  ])("assertionStale(%s, %s)", (expires, now) => {
    expect(principalAssertionStale(expires ?? null, now, SKEW_MS))
      .toBe(oracleAssertionStale(expires, now));
  });

  it.each([
    [false, "aa", "aa", 0, 1],
    [false, "aa", undefined, undefined, 1],
    [true, "aa", "bb", 0, 1],
    [true, "aa", undefined, 0, 1],
    [true, "aa", "aa", 10, 10],
    [true, "aa", "aa", 10, 9],
    [true, "aa", "aa", undefined, 10]
  ])("acceptAssertion(%s, %j, %j, %s, %s)", (ready, holder, envelopeHolder, expires, now) => {
    expect(principalAcceptAssertion(ready, holder, envelopeHolder ?? null, expires ?? null, now))
      .toEqual(oracleAcceptAssertion(ready, holder, envelopeHolder, expires, now));
  });

  it.each([
    ["refused", false, undefined, 0],
    ["absent", false, undefined, 0],
    ["ready", false, undefined, 0],
    ["ready", false, 5, 0],
    ["ready", true, 5, 5],
    ["ready", true, 5, 4],
    ["ready", true, undefined, 5]
  ])("credentialGate(%j, %s, %s, %s)", (kind, present, expires, now) => {
    expect(principalCredentialGate(kind, present, expires ?? null, now))
      .toEqual(oracleCredentialGate(kind, present, expires, now));
  });
});
