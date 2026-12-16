// The holder-key lifecycle (C1-6): one key per page, never persisted; a proof bound to the
// request and the page door; a typed refusal when WebCrypto Ed25519 is missing; and a wipe on
// logout, 401 and page hide. WebCrypto is the real one (Node's), so the Ed25519 signatures these
// tests check are real signatures rather than a stub that would agree with any implementation.
import { webcrypto } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "./api";
import {
  acceptAssertion,
  ASSERTION_REFRESH_SKEW_MS,
  assertionHashHex,
  assertionStale,
  canonicalJson,
  credentialFor,
  ensureHolder,
  forgetPrincipal,
  holderProofMessage,
  holderState,
  principalState,
  rotateHolder,
  type AssertionEnvelope,
  type PrincipalCredential
} from "./principal";

const subtle = webcrypto.subtle;

function unhex(text: string): Uint8Array {
  const bytes = new Uint8Array(text.length / 2);
  for (let index = 0; index < bytes.length; index += 1) {
    bytes[index] = Number.parseInt(text.slice(index * 2, index * 2 + 2), 16);
  }
  return bytes;
}

function assertion(holder: string, expiresAtMs: number): AssertionEnvelope {
  return {
    assertion: {
      v: 1,
      workspace: "11".repeat(16),
      principal: "00".repeat(16),
      role: "operator",
      grant_epoch: 1,
      issued_at_ms: expiresAtMs - 15 * 60 * 1000,
      expires_at_ms: expiresAtMs,
      audience: "workspace",
      policy: "open",
      holder,
      allow_destructive: false,
      nonce: "22".repeat(16)
    },
    signature: "33".repeat(64)
  };
}

/// A ready holder with a live assertion, as the page has after its first mint.
async function readyHolder(): Promise<void> {
  const key = await ensureHolder();
  if (key.kind !== "ready") throw new Error(`no holder: ${JSON.stringify(key)}`);
  const refusal = await acceptAssertion(assertion(key.publicHex, Date.now() + 10 * 60 * 1000));
  expect(refusal).toBeNull();
}

function credential(outcome: Awaited<ReturnType<typeof credentialFor>>): PrincipalCredential {
  if (outcome.kind !== "credential") throw new Error(`no credential: ${JSON.stringify(outcome)}`);
  return outcome.credential;
}

beforeEach(() => {
  forgetPrincipal();
  localStorage.clear();
  sessionStorage.clear();
  vi.stubGlobal("crypto", webcrypto);
});

afterEach(() => {
  forgetPrincipal();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("holder key lifecycle", () => {
  it("a_holder_key_is_generated_once_and_never_persisted", async () => {
    const generate = vi.spyOn(subtle, "generateKey");
    const first = await ensureHolder();
    const second = await ensureHolder();
    expect(first.kind).toBe("ready");
    expect(second).toEqual(first);
    expect(generate).toHaveBeenCalledTimes(1);
    // Nothing persisted: no storage, no cookie.
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
    expect(document.cookie).toBe("");
    // And two concurrent callers still share one generation.
    forgetPrincipal();
    const [left, right] = await Promise.all([ensureHolder(), ensureHolder()]);
    expect(left).toEqual(right);
    expect(generate).toHaveBeenCalledTimes(2);
  });

  it("a_proof_is_bound_to_the_request_and_target", async () => {
    await readyHolder();
    const first = credential(await credentialFor({ method: "GET", path: "/fleet" }));
    const again = credential(await credentialFor({ method: "GET", path: "/fleet" }));
    const other = credential(
      await credentialFor({ method: "POST", path: "/fleet/1/name", body: { name: "x" } })
    );
    // The same request canonicalizes to the same hash; a different method, path or body does not.
    expect(first.proof.proof.request_hash).toBe(again.proof.proof.request_hash);
    expect(first.proof.proof.request_hash).not.toBe(other.proof.proof.request_hash);
    // A fresh nonce per presentation, one page door for the page.
    expect(first.proof.proof.nonce).not.toBe(again.proof.proof.nonce);
    expect(first.proof.proof.target).toMatch(/^page:[0-9a-f]{32}$/);
    expect(first.proof.proof.target).toBe(other.proof.proof.target);
    // The assertion hash is the one both ends compute from the minted envelope.
    expect(first.proof.proof.assertion_hash).toBe(await assertionHashHex(first.assertion));
    // The signature is the holder key's, over the canonical proof message.
    const key = holderState();
    if (key.kind !== "ready") throw new Error("no holder");
    const publicKey = await subtle.importKey(
      "raw",
      unhex(key.publicHex),
      { name: "Ed25519" },
      true,
      ["verify"]
    );
    const signed = await subtle.verify(
      { name: "Ed25519" },
      publicKey,
      unhex(first.proof.signature),
      new TextEncoder().encode(holderProofMessage(first.proof.proof))
    );
    expect(signed).toBe(true);
    // Canonical JSON sorts members and keeps array order.
    expect(canonicalJson({ b: [2, 1], a: { d: null, c: true } })).toBe(
      '{"a":{"c":true,"d":null},"b":[2,1]}'
    );
  });

  it("a_missing_webcrypto_ed25519_is_a_typed_refusal_not_a_bearer", async () => {
    vi.stubGlobal("crypto", {
      getRandomValues: (array: Uint8Array) => webcrypto.getRandomValues(array)
    });
    const state = await ensureHolder();
    expect(state).toMatchObject({ kind: "refused", code: "webcrypto_unavailable" });
    const outcome = await credentialFor({ method: "GET", path: "/session" });
    expect(outcome).toMatchObject({ kind: "refused", code: "webcrypto_unavailable" });

    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      statusText: "OK",
      text: async () => "null"
    });
    vi.stubGlobal("fetch", fetchMock);
    await api.session();
    const init = fetchMock.mock.calls[0]?.[1] as RequestInit;
    const headers = (init.headers ?? {}) as Record<string, string>;
    // No bearer, no principal header: the refusal is visible, not laundered into an authority.
    expect(Object.keys(headers).map((name) => name.toLowerCase())).not.toContain("authorization");
    expect(headers["x-summrise-principal-credential"]).toBeUndefined();
  });

  it("logout_wipes_the_key_and_the_assertion", async () => {
    await readyHolder();
    expect(holderState().kind).toBe("ready");
    expect(principalState().assertion.present).toBe(true);
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue({
        ok: true,
        status: 200,
        statusText: "OK",
        text: async () => JSON.stringify({})
      })
    );
    await api.logout();
    expect(holderState().kind).toBe("absent");
    expect(principalState().assertion.present).toBe(false);
  });

  it("a_401_and_a_page_hide_wipe_the_key_too", async () => {
    await readyHolder();
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue({
        ok: false,
        status: 401,
        statusText: "Unauthorized",
        text: async () => JSON.stringify({ error: "unauthorized" })
      })
    );
    await expect(api.session()).rejects.toThrow();
    expect(holderState().kind).toBe("absent");

    await readyHolder();
    window.dispatchEvent(new Event("pagehide"));
    expect(holderState().kind).toBe("absent");
    expect(principalState().assertion.present).toBe(false);
  });

  it("a_wrong_holder_or_an_expired_assertion_is_refused", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    const wrong = await acceptAssertion(assertion("44".repeat(32), Date.now() + 60_000));
    expect(wrong).toMatchObject({ kind: "refused", code: "holder_mismatch" });
    expect(principalState().assertion.present).toBe(false);

    const expired = await acceptAssertion(assertion(key.publicHex, Date.now() - 1));
    expect(expired).toMatchObject({ kind: "refused", code: "assertion_expired" });
    expect(principalState().assertion.present).toBe(false);
  });

  it("rotation_replaces_the_key_and_drops_the_old_assertion", async () => {
    await readyHolder();
    const before = holderState();
    if (before.kind !== "ready") throw new Error("no holder");
    const rotated = await rotateHolder();
    if (rotated.kind !== "ready") throw new Error(`no rotated holder: ${JSON.stringify(rotated)}`);
    expect(rotated.publicHex).not.toBe(before.publicHex);
    // The old assertion names the old holder, so it is wiped with the key rather than kept.
    expect(principalState().assertion.present).toBe(false);
    const refusal = await acceptAssertion(assertion(before.publicHex, Date.now() + 60_000));
    expect(refusal).toMatchObject({ kind: "refused", code: "holder_mismatch" });
  });

  it("an_expired_assertion_is_refused_and_dropped", async () => {
    await readyHolder();
    vi.spyOn(Date, "now").mockReturnValue(Date.now() + 11 * 60 * 1000);
    const outcome = await credentialFor({ method: "GET", path: "/fleet" });
    expect(outcome).toMatchObject({ kind: "refused", code: "assertion_expired" });
    expect(principalState().assertion.present).toBe(false);
  });

  it("a_mint_binds_the_holder_and_every_request_carries_its_proof", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    const minted = assertion(key.publicHex, Date.now() + 10 * 60 * 1000);
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        text: async () => JSON.stringify(minted)
      })
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        text: async () => JSON.stringify({ authenticated: true })
      });
    vi.stubGlobal("fetch", fetchMock);

    const prepared = await api.principal.prepare();
    expect(prepared).toMatchObject({ assertion: { present: true } });
    const mintCall = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(mintCall[0]).toBe("/principal/assertion");
    expect(mintCall[1].method).toBe("POST");
    expect(JSON.parse(String(mintCall[1].body))).toEqual({
      holder: key.publicHex,
      audience: "workspace"
    });

    await api.session();
    const sessionCall = fetchMock.mock.calls[1] as [string, RequestInit];
    expect(sessionCall[0]).toBe("/session");
    const credential = JSON.parse(
      (sessionCall[1].headers as Record<string, string>)["x-summrise-principal-credential"]
    ) as PrincipalCredential;
    expect(credential.assertion.assertion.holder).toBe(key.publicHex);
    expect(credential.proof.proof.target).toMatch(/^page:[0-9a-f]{32}$/);
    expect(credential.proof.proof.assertion_hash).toBe(await assertionHashHex(minted));
  });

  it("a_mint_reports_its_subkey_certificate_into_the_credential", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    const minted = assertion(key.publicHex, Date.now() + 10 * 60 * 1000);
    const certificate = {
      epoch: 1,
      public_key: "55".repeat(32),
      issued_at_ms: Date.now(),
      signature: "66".repeat(64)
    };
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        headers: new Headers({ "x-summrise-subkey": JSON.stringify(certificate) }),
        text: async () => JSON.stringify(minted)
      })
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        headers: new Headers(),
        text: async () => JSON.stringify({ authenticated: true })
      });
    vi.stubGlobal("fetch", fetchMock);

    const prepared = await api.principal.prepare();
    expect(prepared).toMatchObject({ assertion: { present: true }, subkey: certificate });

    await api.session();
    const sessionCall = fetchMock.mock.calls[1] as [string, RequestInit];
    const credential = JSON.parse(
      (sessionCall[1].headers as Record<string, string>)["x-summrise-principal-credential"]
    ) as PrincipalCredential;
    expect(credential.subkey).toEqual(certificate);
  });

  it("no_certificate_header_leaves_the_credential_unchanged", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    const minted = assertion(key.publicHex, Date.now() + 10 * 60 * 1000);
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        headers: new Headers(),
        text: async () => JSON.stringify(minted)
      })
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        headers: new Headers(),
        text: async () => JSON.stringify({ authenticated: true })
      });
    vi.stubGlobal("fetch", fetchMock);

    const prepared = await api.principal.prepare();
    expect(prepared).toMatchObject({ subkey: null });

    await api.session();
    const sessionCall = fetchMock.mock.calls[1] as [string, RequestInit];
    const credential = JSON.parse(
      (sessionCall[1].headers as Record<string, string>)["x-summrise-principal-credential"]
    ) as PrincipalCredential;
    expect("subkey" in credential).toBe(false);
  });

  it("a_stale_assertion_is_re_minted_before_the_request", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    // An assertion inside the refresh skew: still live, but the page asks for a fresh one first.
    expect(await acceptAssertion(assertion(key.publicHex, Date.now() + 30_000))).toBeNull();
    const fresh = assertion(key.publicHex, Date.now() + 10 * 60 * 1000);
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        text: async () => JSON.stringify(fresh)
      })
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        statusText: "OK",
        text: async () => JSON.stringify({ authenticated: true })
      });
    vi.stubGlobal("fetch", fetchMock);

    await api.session();
    const mintCall = fetchMock.mock.calls[0] as [string, RequestInit];
    const sessionCall = fetchMock.mock.calls[1] as [string, RequestInit];
    expect(mintCall[0]).toBe("/principal/assertion");
    // The mint's authority is the session; a near-expiry credential is not attached to it.
    expect(
      (mintCall[1].headers as Record<string, string>)["x-summrise-principal-credential"]
    ).toBeUndefined();
    expect(
      (sessionCall[1].headers as Record<string, string>)["x-summrise-principal-credential"]
    ).toBeDefined();
  });

  it("a_fresh_full_ttl_assertion_is_not_stale_until_the_last_minute", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    const now = Date.now();
    const fullTtl = 5 * 60 * 1000;
    expect(await acceptAssertion(assertion(key.publicHex, now + fullTtl))).toBeNull();
    // Fresh at the start and through the first four minutes (60 s skew on a 300 s TTL).
    expect(assertionStale(now)).toBe(false);
    expect(assertionStale(now + fullTtl - ASSERTION_REFRESH_SKEW_MS - 1)).toBe(false);
    // Stale in the final minute, including the boundary the wasm uses (`now >= expires - skew`).
    expect(assertionStale(now + fullTtl - ASSERTION_REFRESH_SKEW_MS)).toBe(true);
    expect(assertionStale(now + fullTtl - ASSERTION_REFRESH_SKEW_MS + 1)).toBe(true);
  });

  it("a_fresh_full_ttl_assertion_is_reused_across_requests_without_re_minting", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    const now = Date.now();
    expect(await acceptAssertion(assertion(key.publicHex, now + 5 * 60 * 1000))).toBeNull();
    const fetchMock = vi.fn(async (_path: string, _init: RequestInit) => ({
      ok: true,
      status: 200,
      statusText: "OK",
      text: async () => JSON.stringify({ authenticated: true })
    }));
    vi.stubGlobal("fetch", fetchMock);

    await api.session();
    await api.session();

    expect(fetchMock.mock.calls.map((call) => call[0])).toEqual(["/session", "/session"]);
    const credentials = fetchMock.mock.calls.map((call) =>
      JSON.parse(
        (call[1].headers as Record<string, string>)["x-summrise-principal-credential"]
      )
    ) as PrincipalCredential[];
    expect(credentials[0].assertion.assertion.expires_at_ms).toBe(now + 5 * 60 * 1000);
    expect(credentials[1].assertion.assertion.expires_at_ms).toBe(now + 5 * 60 * 1000);
    expect(credentials[1].proof.proof.assertion_hash).toBe(credentials[0].proof.proof.assertion_hash);
  });

  it("starting_the_holder_never_logs_the_key", async () => {
    const key = await ensureHolder();
    if (key.kind !== "ready") throw new Error("no holder");
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue({
        ok: true,
        status: 200,
        statusText: "OK",
        text: async () => JSON.stringify(assertion(key.publicHex, Date.now() + 10 * 60 * 1000))
      })
    );
    const names = ["log", "info", "warn", "error", "debug"] as const;
    const spies = names.map((name) => vi.spyOn(console, name).mockImplementation(() => {}));

    await api.principal.prepare();

    // The holder key is a secret: its public half may be named to the console, never written to a
    // log, and the private half is not even exportable. The page start is silent on success.
    const written = spies
      .flatMap((spy) => spy.mock.calls)
      .flat()
      .map((value) => String(value))
      .join("\n");
    expect(written).not.toContain(key.publicHex);
    expect(written).not.toMatch(/privateKey|private_key/);
    expect(written).toBe("");
  });
});
