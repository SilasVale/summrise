import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ANCHOR_FP,
  ANCHOR_PUB,
  DEV_A,
  DEV_B,
  FENCE_1,
  FENCE_2,
  GROUP_ID,
  NOW_MS,
  failReply,
  localOnlyStatus,
  makeFetch,
  parsedStatus,
  removedStatus,
  renderPanel,
  reply,
  stubClipboard
} from "./LocalGroupTestKit";
import {
  ANCHOR_HEAD_COMMAND,
  ANCHOR_PREPARE_COMMAND,
  ANCHOR_SIGN_COMMAND,
  ANCHOR_VERIFY_COMMAND
} from "./LocalGroupShared";

const HEAD = {
  fence_id: FENCE_1,
  generation: 4,
  epoch: 2,
  group_id: GROUP_ID,
  group_name: "Local",
  verified: true
};

const BASE_VIEW = {
  needed: false,
  reason: null,
  anchor: { configured: true, pubkey: ANCHOR_PUB, fingerprint: ANCHOR_FP },
  head: HEAD,
  conflict: null,
  pending: null,
  last_recovery: null
};

const CONFLICT = {
  generation: 5,
  base_fence_id: FENCE_1,
  observed_ms: NOW_MS,
  resolution: "anchor_recovery",
  candidates: [
    { record_id: "8".repeat(64), reason: "admin.remove", target_device_id: DEV_B, eligible_signers: [DEV_A], observed_ms: NOW_MS },
    { record_id: "9".repeat(64), reason: "admin.add", target_device_id: DEV_B, eligible_signers: [DEV_A, DEV_B], observed_ms: NOW_MS }
  ]
};

/** The display-only canonical head fence (`anchor-head --out` writes the same file); the CLI takes the chain proof. */
const HEAD_FENCE = {
  id: FENCE_1,
  group_id: GROUP_ID,
  generation: 4,
  snapshot: { epoch: 2, name: "Local", members: [DEV_A], admins: [DEV_A], anchor_pubkey: ANCHOR_PUB, tokens: [], revocations: [] }
};

/** The plain signed recovery fence `anchor-sign` writes. */
const SIGNED_FENCE = {
  id: FENCE_2,
  group_id: GROUP_ID,
  kind: "fence",
  reason: "recovery",
  generation: 5,
  prev_fence: FENCE_1,
  snapshot: { epoch: 3, name: "Local", members: [DEV_A, DEV_B], admins: [DEV_A], anchor_pubkey: ANCHOR_PUB, tokens: [], revocations: [] }
};

function b64url(value: unknown): string {
  const bytes = new TextEncoder().encode(JSON.stringify(value));
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function unb64url(blob: string): string {
  const normalized = blob.replace(/-/g, "+").replace(/_/g, "/");
  return atob(normalized + "=".repeat((4 - (normalized.length % 4)) % 4));
}

const EXPORT_ENVELOPE = {
  v: 1,
  kind: "recovery_head",
  group_id: GROUP_ID,
  group_name: "Local",
  anchor_pubkey: ANCHOR_PUB,
  fence: HEAD_FENCE,
  genesis: { id: "0".repeat(64), group_id: GROUP_ID },
  fences: [],
  ops: [],
  chain: [FENCE_1],
  created_ms: NOW_MS
};

const EXPORTED = {
  blob: b64url(EXPORT_ENVELOPE),
  kind: "recovery_head",
  created_ms: NOW_MS,
  head: HEAD,
  anchor_pubkey: ANCHOR_PUB,
  group_id: GROUP_ID,
  group_name: "Local"
};

const EXPORTED_HEAD_JSON = `${JSON.stringify(HEAD_FENCE, null, 2)}\n`;

const ADMIN = parsedStatus({ admins: [DEV_A] });

function hook(selector: string): HTMLElement {
  const element = document.querySelector(selector);
  if (element === null) throw new Error(`missing hook ${selector}`);
  return element as HTMLElement;
}

function recoveryRoutes(view: Record<string, unknown>, extra: Record<string, () => Response> = {}) {
  return makeFetch({
    "GET /api/group/recovery": () => reply(200, view),
    ...extra
  });
}

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("recovery facts and anchor", () => {
  it("shows anchor facts, canonical head, the offline steps and the no-key-on-page rule", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW);
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    await waitFor(() => expect(hook("[data-lf-recovery-head-state]")).toHaveTextContent("Verified from the local chain"));
    expect(screen.getByRole("heading", { name: "Recovery" })).toBeInTheDocument();
    expect(hook("[data-lf-recovery-needed='false']")).toHaveTextContent(/No recovery change is needed right now/);
    expect(hook("[data-lf-recovery-anchor]")).toHaveTextContent(ANCHOR_FP);
    expect(hook("[data-lf-anchor-pubkey]")).toHaveTextContent(ANCHOR_PUB);
    expect(hook("[data-lf-recovery-head]")).toHaveTextContent(FENCE_1);
    expect(hook("[data-lf-recovery-head]")).toHaveTextContent("Local");
    expect(document.body.textContent).toMatch(/The page never holds the anchor private key\./);
    expect(document.body.textContent).toMatch(/Only an anchor-signed recovery change can resolve a deadlock or reset members and admins; admin quorum cannot rotate the anchor\./);
    // The offline ceremony names the real landed flags and the proof/blob flow; anchor-sign only signs.
    const text = document.body.textContent ?? "";
    for (const command of [ANCHOR_HEAD_COMMAND, ANCHOR_PREPARE_COMMAND, ANCHOR_SIGN_COMMAND, ANCHOR_VERIFY_COMMAND]) {
      expect(text).toContain(command);
    }
    expect(ANCHOR_HEAD_COMMAND).toContain(
      "anchor-head --data <synced-member-data> --out canonical-head.json --proof-out canonical-head-proof.json"
    );
    expect(ANCHOR_PREPARE_COMMAND).toContain(
      "anchor-prepare --prev-fence canonical-head-proof.json --out recovery-proposal.json"
    );
    expect(ANCHOR_SIGN_COMMAND).toContain(
      "anchor-sign --fence recovery-proposal.json --prev-fence canonical-head-proof.json --seed-file anchor.seed --out signed-recovery-fence.json"
    );
    expect(ANCHOR_VERIFY_COMMAND).toContain(
      "anchor-verify --fence signed-recovery-fence.json --prev-fence canonical-head-proof.json --import-out recovery-import-wrapper.json --blob-out recovery-import.blob"
    );
    const anchorFlow = hook("[data-lf-anchor-flow]");
    expect(anchorFlow).toHaveTextContent(/anchor-head --proof-out.*anchor-prepare.*anchor-sign.*anchor-verify/);
    expect(anchorFlow).toHaveTextContent(/canonical-head\.json is display-only, not a chain proof/);
    expect(anchorFlow).toHaveTextContent(/wrapper\/blob \(fresh or removed machine\)/);
    const flow = hook("[data-lf-recovery-flow]");
    expect(flow).toHaveTextContent(
      /anchor-prepare builds the unsigned recovery fence from the chain proof; anchor-sign only signs that prepared proposal; anchor-verify checks the signed fence against the same chain proof and writes the import wrapper\/blob \(--import-out\/--blob-out\)/
    );
    expect(flow).toHaveTextContent(/A bare non-genesis canonical-head\.json is display-only and is refused as --prev-fence/);
    expect(hook("[data-lf-recovery-prepare-hint]")).toHaveTextContent(/--members.*--admins.*--epoch.*--anchor-pubkey/);
    expect(hook("[data-lf-recovery-prepare-hint]")).toHaveTextContent(/--allow-pending-acceptances/);
    const importHint = hook("[data-lf-recovery-import-hint]");
    expect(importHint).toHaveTextContent(/Existing-ledger member.*paste the plain signed fence JSON that anchor-sign wrote/);
    expect(importHint).toHaveTextContent(/Fresh machine, or a last head that is not the recovery.s previous head: paste the proof wrapper JSON from anchor-verify --import-out \(chain proof and any operations\)/);
    expect(screen.getByLabelText("Signed recovery change")).toHaveAttribute(
      "placeholder",
      "Paste the signed recovery fence JSON, the anchor-verify wrapper JSON, or a base64url blob"
    );
    expect(text).not.toMatch(/Copy the plain head JSON for anchor-prepare/);
    expect(text).not.toMatch(/save it as canonical-head\.json for anchor-prepare/);
    expect(text).not.toMatch(/build and sign the recovery change/);
    expect(text).not.toMatch(/anchor-sign builds the fence/);
    expect(screen.getAllByRole("link", { name: /Offline anchor tool and runbook/ })[0].getAttribute("href")).toContain("QUICKSTART.md");
    expect(document.querySelectorAll("input")).toHaveLength(0);
    for (const field of Array.from(document.querySelectorAll("textarea"))) {
      expect(field.getAttribute("aria-label") ?? "").not.toMatch(/private|seed/i);
    }
    expect(hook("[data-lf-recovery-export]")).toBeEnabled();
    expect(hook("[data-lf-recovery-import]")).toBeDisabled();
    expect(hook("[data-lf-recovery-no-acceptance]")).toHaveTextContent(/does not need to accept a recovery change right now/);
    expectNoHostCopy();
  });

  it("shows the deadlock candidates and explains only anchor recovery resolves it", async () => {
    const view = { ...BASE_VIEW, needed: true, reason: "admin_conflict", conflict: CONFLICT };
    const { fetchFn } = recoveryRoutes(view);
    renderPanel({
      view: "recovery",
      status: parsedStatus({
        admins: [DEV_A, DEV_B],
        sync: { state: "stale", adminConflict: CONFLICT },
        recovery: { needed: true, reason: "admin_conflict" }
      }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-admin-conflict]")).toBeInTheDocument());
    expect(hook("[data-lf-recovery-needed='true']")).toHaveTextContent(/Recovery needed\./);
    expect(hook("[data-lf-recovery-needed='true']")).toHaveTextContent(/Two valid admin changes at the same generation conflict/);
    const conflict = hook("[data-lf-admin-conflict]");
    expect(conflict).toHaveTextContent("admin.remove");
    expect(conflict).toHaveTextContent("admin.add");
    expect(conflict).toHaveTextContent(/eligible signers: workshop/);
    expect(conflict).toHaveTextContent(/eligible signers: workshop, attic/);
    expect(conflict).toHaveTextContent(/Changes and invites carried by the retracted admin change were dropped and must be reissued/);
    expect(document.querySelector("[data-lf-warning='recovery-no-anchor']")).toBeNull();
    expect(hook("[data-lf-recovery-export]")).toBeEnabled();
    expectNoHostCopy();
  });

  it("explains a lost-admin recovery need", async () => {
    const { fetchFn } = recoveryRoutes({ ...BASE_VIEW, needed: true, reason: "lost_admin" });
    renderPanel({
      view: "recovery",
      status: parsedStatus({ recovery: { needed: true, reason: "lost_admin" } }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-recovery-needed='true']")).toHaveTextContent(/The admins needed for this change are lost or offline/));
    expect(document.body.textContent).toMatch(
      /Export the chain-proof recovery head under Recovery \(or run anchor-head --proof-out\), prepare and sign a recovery proposal offline with the anchor tools, and import the signed change\./
    );
  });

  it("says break-glass recovery is unavailable when no anchor is on record, and disables export", async () => {
    const view = {
      ...BASE_VIEW,
      needed: true,
      reason: "admin_conflict",
      conflict: CONFLICT,
      anchor: { configured: false, pubkey: null, fingerprint: null }
    };
    const { fetchFn } = recoveryRoutes(view);
    renderPanel({
      view: "recovery",
      status: parsedStatus({
        admins: [DEV_A, DEV_B],
        anchor: { configured: false, pubkey: null, fingerprint: null },
        sync: { state: "stale", adminConflict: CONFLICT },
        recovery: { needed: true, reason: "admin_conflict" }
      }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-warning='recovery-no-anchor']")).toBeInTheDocument());
    const warning = hook("[data-lf-warning='recovery-no-anchor']");
    expect(warning).toHaveTextContent(/No recovery anchor is on record\./);
    expect(warning).toHaveTextContent(/Break-glass recovery is unavailable — restore from backup or create a new group\./);
    expect(warning).toHaveTextContent(/This conflict cannot be resolved by the anchor — restore from backup or create a new group\./);
    expect(hook("[data-lf-recovery-export]")).toBeDisabled();
    expect(hook("[data-lf-anchor-state]")).toHaveAttribute("data-lf-anchor-state", "missing");
  });

  it("shows the last recovery change when the view carries one", async () => {
    const { fetchFn } = recoveryRoutes({ ...BASE_VIEW, last_recovery: { fence_id: FENCE_2, finalized_ms: NOW_MS, epoch: 3 } });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    await waitFor(() => expect(hook("[data-lf-recovery-last]")).toHaveTextContent(/Last recovery change/));
    expect(hook("[data-lf-recovery-last]")).toHaveTextContent("222222222222");
    expect(hook("[data-lf-recovery-last]")).toHaveTextContent(/Epoch/);
    expect(hook("[data-lf-recovery-last]")).toHaveTextContent("3");
  });

  it("shows the migration facts and the retired device-token note", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW);
    renderPanel({
      view: "recovery",
      status: parsedStatus({
        migration: { migrated: true, from: "2.2.0-host", epoch: 2, bundle_hash: "9".repeat(64), migrated_ms: NOW_MS, pilot: false }
      }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-recovery-migration]")).toHaveTextContent(/Migrated from 2\.2\.0-host · epoch 2 · bundle 999999999999/));
    expect(hook("[data-lf-recovery-migration]")).toHaveTextContent(/device tokens were retired and must be re-minted as fleet tokens or replaced by local \/mcp/);
  });
});

describe("export the recovery head", () => {
  it("exports the chain-proof blob and the display-only head JSON, offers copy and download, keeps it in memory only and logs nothing", async () => {
    const clipboard = stubClipboard();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const log = vi.spyOn(console, "log").mockImplementation(() => {});
    try {
      const { fetchFn, calls } = recoveryRoutes(BASE_VIEW, {
        "POST /api/group/recovery/export": () => reply(200, EXPORTED)
      });
      const harness = renderPanel({ view: "recovery", status: ADMIN, fetchFn });
      await waitFor(() => expect(hook("[data-lf-recovery-export]")).toBeEnabled());
      fireEvent.click(hook("[data-lf-recovery-export]"));
      await waitFor(() => expect(hook("[data-lf-recovery-exported]")).toBeInTheDocument());
      expect(calls.find((call) => call.url === "/api/group/recovery/export")?.body).toEqual({});
      expect(hook("[data-lf-recovery-exported]")).toHaveTextContent(/head 111111111111/);
      // The plain canonical-head fence JSON is decoded for display only (anchor-head --out writes the
      // same file); the chain-proof blob is what anchor-prepare/sign/verify --prev-fence take.
      expect(hook("[data-lf-recovery-head-json]")).toHaveValue(EXPORTED_HEAD_JSON);
      expect(JSON.parse((hook("[data-lf-recovery-head-json]") as HTMLTextAreaElement).value)).toEqual(HEAD_FENCE);
      const download = hook("[data-lf-recovery-head-download]");
      expect(download).toHaveAttribute("download", "canonical-head.json");
      expect(download.getAttribute("href")).toContain("data:application/json");
      expect(decodeURIComponent((download.getAttribute("href") ?? "").split(",")[1] ?? "")).toBe(EXPORTED_HEAD_JSON);
      expect(document.querySelector("[data-lf-recovery-blob]")).toHaveValue(EXPORTED.blob);
      expect(document.body.textContent).toMatch(
        /Move the chain-proof blob to the offline anchor medium as recovery-head\.blob for anchor-prepare\/anchor-sign\/anchor-verify --prev-fence/
      );
      expect(document.body.textContent).toMatch(/Plain head fence JSON — display only/);
      expect(document.body.textContent).toMatch(
        /It is not a chain proof; anchor-prepare \/ anchor-sign \/ anchor-verify refuse a bare non-genesis head as --prev-fence/
      );
      expect(document.body.textContent).toMatch(
        /Chain-proof recovery_head blob — save it as recovery-head\.blob and pass it as --prev-fence to anchor-prepare \/ anchor-sign \/ anchor-verify/
      );
      // P1-3 ops fix: the page blob is a complete chain proof (stored operations included), so the
      // old "omits ops / ledger first" caveat must be gone.
      const proofNote = hook("[data-lf-recovery-proof-note]");
      expect(proofNote).toHaveTextContent(
        /The page blob carries the chain proof and stored operations \(for example a committed token revocation\), so it works as --prev-fence after operation-carrying heads/
      );
      expect(proofNote).toHaveTextContent(
        /anchor-verify --import-out \/ --blob-out writes the \{fence, genesis, fences\[, ops\]\} wrapper\/blob that carries them for a fresh or removed machine/
      );
      expect(proofNote).toHaveTextContent(
        /If an older blob, or a proof exported without --data, still lacks operations, re-export the head on an honest synced member with anchor-head --data <synced-member-data> --proof-out canonical-head-proof\.json/
      );
      expect(document.body.textContent).not.toMatch(/omits ops|ledger first|Operation-carrying heads/);
      fireEvent.click(screen.getByRole("button", { name: "Copy head JSON" }));
      await waitFor(() => expect(clipboard.written).toEqual([EXPORTED_HEAD_JSON]));
      fireEvent.click(screen.getByRole("button", { name: "Copy head blob" }));
      await waitFor(() => expect(clipboard.written).toEqual([EXPORTED_HEAD_JSON, EXPORTED.blob]));
      expect(harness.onChanged).not.toHaveBeenCalled();
      expect(setItem).not.toHaveBeenCalled();
      expect(localStorage.length).toBe(0);
      expect(log).not.toHaveBeenCalled();
    } finally {
      clipboard.restore();
    }
  });

  it("shows a named decode failure when the exported blob is malformed, while still offering the blob", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/export": () => reply(200, { ...EXPORTED, blob: "not base64!" })
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    await waitFor(() => expect(hook("[data-lf-recovery-export]")).toBeEnabled());
    fireEvent.click(hook("[data-lf-recovery-export]"));
    await waitFor(() => expect(hook("[data-lf-recovery-head-json-error]")).toHaveTextContent(/could not be decoded on this page/));
    expect(document.querySelector("[data-lf-recovery-head-json]")).toBeNull();
    expect(hook("[data-lf-recovery-blob]")).toHaveValue("not base64!");
  });

  it("shows a named decode failure when the exported blob is JSON without a head fence", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/export": () => reply(200, { ...EXPORTED, blob: b64url({ kind: "recovery_head", chain: [] }) })
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    await waitFor(() => expect(hook("[data-lf-recovery-export]")).toBeEnabled());
    fireEvent.click(hook("[data-lf-recovery-export]"));
    await waitFor(() => expect(hook("[data-lf-recovery-head-json-error]")).toHaveTextContent(/did not carry a head fence/));
    expect(document.querySelector("[data-lf-recovery-head-json]")).toBeNull();
  });

  it("offers Retry after a 503 storage_error on export", async () => {
    let attempts = 0;
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/export": () => {
        attempts += 1;
        return attempts === 1 ? failReply(503, "storage_error") : reply(200, EXPORTED);
      }
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    await waitFor(() => expect(hook("[data-lf-recovery-export]")).toBeEnabled());
    fireEvent.click(hook("[data-lf-recovery-export]"));
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-error']")).toHaveTextContent(/could not be saved or read/));
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(hook("[data-lf-recovery-exported]")).toBeInTheDocument());
    expect(attempts).toBe(2);
  });

  it("allows a removed machine to export its last head but warns it may be stale, and explains re-admission", async () => {
    const view = { ...BASE_VIEW, head: { ...HEAD, verified: false } };
    const { fetchFn } = recoveryRoutes(view, { "POST /api/group/recovery/export": () => reply(200, { ...EXPORTED, head: { ...HEAD, verified: false } }) });
    renderPanel({ view: "recovery", status: removedStatus(), fetchFn });
    await waitFor(() => expect(hook("[data-lf-recovery-head-state]")).toHaveTextContent("Not verified"));
    expect(hook("[data-lf-warning='recovery-stale-head']")).toHaveTextContent(/Recovered from a removed or offline device: import the canonical head and its chain proof from an honest member first — a stale prev_fence is invalid/);
    expect(hook("[data-lf-recovery-not-joined]")).toHaveTextContent(/This machine was removed from the group\. Local data is kept\./);
    expect(hook("[data-lf-recovery-export]")).toBeEnabled();
    fireEvent.click(hook("[data-lf-recovery-export]"));
    await waitFor(() => expect(hook("[data-lf-recovery-exported]")).toHaveTextContent(/\(unverified\)/));
  });

  it("keeps export disabled for a machine that is not in the group and explains the import path", async () => {
    const view = {
      ...BASE_VIEW,
      needed: false,
      anchor: { configured: false, pubkey: null, fingerprint: null },
      head: null
    };
    const { fetchFn } = recoveryRoutes(view);
    renderPanel({ view: "recovery", status: localOnlyStatus(), fetchFn });
    await waitFor(() => expect(hook("[data-lf-recovery-export]")).toBeDisabled());
    expect(document.body.textContent).toMatch(/Only a machine in the group \(or a removed machine with its last head\) can export/);
    expect(hook("[data-lf-warning='recovery-no-anchor']")).toBeInTheDocument();
    expect(document.body.textContent).toMatch(/This machine is not in a group\. Import a signed recovery change to join or re-admit it/);
  });
});

describe("import a signed recovery change", () => {
  it("wraps a pasted signed fence JSON as a blob, posts {blob}, applies it and refreshes", async () => {
    const { fetchFn, calls } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () =>
        reply(200, {
          applied: true,
          state: "applied",
          fence_id: FENCE_2,
          generation: 5,
          epoch: 3,
          joined: true,
          removed: false,
          needs_acceptance_from: [],
          group: { id: GROUP_ID, name: "Local" }
        })
    });
    const harness = renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    // The exact plain file `anchor-sign --out` writes, pretty-printed with a trailing newline.
    fireEvent.change(screen.getByLabelText("Signed recovery change"), {
      target: { value: `${JSON.stringify(SIGNED_FENCE, null, 2)}\n` }
    });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => {
      const posted = calls.find((call) => call.url === "/api/group/recovery/import");
      expect(posted).toBeDefined();
      const body = posted?.body as { blob: string };
      expect(Object.keys(body)).toEqual(["blob"]);
      expect(JSON.parse(unb64url(body.blob))).toEqual(SIGNED_FENCE);
    });
    await waitFor(() => expect(hook("[data-lf-recovery-applied]")).toHaveTextContent(/Recovery change applied\. This machine is back in the group/));
    expect(hook("[data-lf-recovery-result]")).toHaveAttribute("data-lf-recovery-import-state", "applied");
    expect(screen.getByLabelText("Signed recovery change")).toHaveValue("");
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("accepts a chain-proof wrapper JSON (signed fence + genesis + fences) for a fresh machine", async () => {
    const wrapper = {
      fence: SIGNED_FENCE,
      genesis: { id: "0".repeat(64), group_id: GROUP_ID },
      fences: [{ id: FENCE_1, group_id: GROUP_ID, generation: 4 }]
    };
    const { fetchFn, calls } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () =>
        reply(200, {
          applied: false,
          state: "awaiting_acceptance",
          fence_id: FENCE_2,
          generation: 5,
          epoch: 3,
          joined: false,
          needs_acceptance_from: [{ id: DEV_A, name: "workshop" }]
        })
    });
    renderPanel({ view: "recovery", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: JSON.stringify(wrapper) } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => {
      const posted = calls.find((call) => call.url === "/api/group/recovery/import");
      const body = posted?.body as { blob: string };
      expect(JSON.parse(unb64url(body.blob))).toEqual(wrapper);
    });
    await waitFor(() => expect(hook("[data-lf-recovery-awaiting]")).toHaveTextContent(/waiting for acceptance from: workshop/));
  });

  it.each([
    ["{not json", /looks like JSON but is not valid JSON/],
    ['{"hello":"world"}', /not a signed recovery fence/],
    ['{"fence":{"bad":"shape"}}', /not a signed recovery fence/],
    ["not a recovery blob!", /neither a signed recovery fence JSON, a proof wrapper, nor a base64url recovery blob/]
  ])("refuses malformed recovery input %s locally and posts nothing", async (value, pattern) => {
    const { fetchFn, calls } = recoveryRoutes(BASE_VIEW);
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-error']")).toHaveTextContent(pattern));
    expect(calls.filter((call) => call.url === "/api/group/recovery/import")).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(document.querySelector("[data-lf-recovery-result]")).toBeNull();
    // The pasted text stays so the operator can correct it.
    expect(screen.getByLabelText("Signed recovery change")).toHaveValue(value);
  });

  it("explains that a fresh machine needs a chain-proof blob, not just the signed fence JSON", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () =>
        failReply(400, "invalid_recovery_blob", "this machine has no group state and the blob carries no chain proof")
    });
    renderPanel({ view: "recovery", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: JSON.stringify(SIGNED_FENCE) } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() =>
      expect(hook("[data-lf-group-error='recovery-error']")).toHaveTextContent(
        /This machine has no group state yet, so a raw signed fence alone cannot be verified here\. Paste the proof wrapper or base64url blob that anchor-verify --import-out\/--blob-out wrote, or join with a fresh invite\. Nothing was applied\./
      )
    );
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("applies a signed change, reports applied and refreshes", async () => {
    const { fetchFn, calls } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () =>
        reply(200, {
          applied: true,
          state: "applied",
          fence_id: FENCE_2,
          generation: 5,
          epoch: 3,
          joined: true,
          removed: false,
          needs_acceptance_from: [],
          group: { id: GROUP_ID, name: "Local" }
        })
    });
    const harness = renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: " c2lnbmVk " } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/recovery/import")?.body).toEqual({ blob: "c2lnbmVk" }));
    await waitFor(() => expect(hook("[data-lf-recovery-applied]")).toHaveTextContent(/Recovery change applied\. This machine is back in the group/));
    expect(hook("[data-lf-recovery-result]")).toHaveAttribute("data-lf-recovery-import-state", "applied");
    expect(hook("[data-lf-notice='recovery-notice']")).toHaveTextContent(/Recovery change applied\./);
    expect(screen.getByLabelText("Signed recovery change")).toHaveValue("");
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("reports awaiting acceptance with the missing machines and never claims applied", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () =>
        reply(200, {
          applied: false,
          state: "awaiting_acceptance",
          fence_id: FENCE_2,
          generation: 5,
          epoch: 3,
          needs_acceptance_from: [
            { id: DEV_A, name: "workshop" },
            { id: DEV_B, name: "attic" }
          ]
        })
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: "c2lnbmVk" } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => expect(hook("[data-lf-recovery-awaiting]")).toHaveTextContent(/waiting for acceptance from: workshop and attic/));
    expect(hook("[data-lf-recovery-result]")).toHaveAttribute("data-lf-recovery-import-state", "awaiting_acceptance");
    expect(document.querySelector("[data-lf-recovery-applied]")).toBeNull();
    expect(hook("[data-lf-notice='recovery-notice']")).toHaveTextContent(/Acceptance is still required before it applies/);
  });

  it("reports not_included when the machine is not in the recovered member set", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () =>
        reply(200, {
          applied: true,
          state: "not_included",
          fence_id: FENCE_2,
          generation: 5,
          epoch: 3,
          joined: false,
          removed: true,
          needs_acceptance_from: []
        })
    });
    renderPanel({ view: "recovery", status: removedStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: "c2lnbmVk" } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => expect(hook("[data-lf-recovery-not-included]")).toHaveTextContent(/This machine is not in the recovered member set\. It stays removed; local data is kept\./));
    expect(hook("[data-lf-recovery-result]")).toHaveAttribute("data-lf-recovery-import-state", "not_included");
    expect(document.querySelector("[data-lf-recovery-applied]")).toBeNull();
    expect(document.body.textContent).not.toMatch(/back in the group/);
  });

  it("names stale_prev_fence and tells the operator to export a fresh head", async () => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () => failReply(409, "stale_prev_fence")
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: "c2lnbmVk" } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-error']")).toHaveTextContent(/based on an older group state, not the current canonical head\. Export a fresh chain proof from an honest member \(anchor-head --proof-out\) and prepare and sign it again\./));
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(document.querySelector("[data-lf-recovery-result]")).toBeNull();
  });

  it.each([
    ["anchor_signature_invalid", 409, /The recovery change's anchor signature did not verify\. Nothing was applied\./],
    ["wrong_anchor", 409, /This recovery change was signed by a key that is not this group's recovery anchor\. Nothing was applied\./],
    ["wrong_group", 409, /This change belongs to a different group\. Nothing was applied\./],
    ["invalid_recovery_blob", 400, /That is not a valid signed recovery change\. Nothing was applied\./],
    ["already_applied", 409, /This change was already applied\./],
    ["recovery_already_pending", 409, /A different recovery change is already pending\. Finish or resolve it first\./]
  ])("names the recovery import refusal %s", async (code, status, pattern) => {
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () => failReply(status, code)
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: "c2lnbmVk" } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-error']")).toHaveTextContent(pattern));
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("offers Retry with Retry-After wording on rate_limited", async () => {
    let attempts = 0;
    const { fetchFn } = recoveryRoutes(BASE_VIEW, {
      "POST /api/group/recovery/import": () => {
        attempts += 1;
        return attempts === 1
          ? failReply(429, "rate_limited", "slow down", 4000)
          : reply(200, { applied: true, state: "applied", joined: true, removed: false, needs_acceptance_from: [] });
      }
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed recovery change"), { target: { value: "c2lnbmVk" } });
    fireEvent.click(hook("[data-lf-recovery-import]"));
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-error']")).toHaveTextContent(/Too many attempts\. Wait a moment and try again\. Retry in about 4 seconds\./));
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(hook("[data-lf-recovery-applied]")).toBeInTheDocument());
    expect(attempts).toBe(2);
  });
});

describe("recovery acceptance", () => {
  const PENDING = {
    fence_id: FENCE_2,
    state: "awaiting_acceptance",
    needs_my_acceptance: true,
    missing_acceptance: [{ id: DEV_A, name: "workshop" }],
    imported_ms: NOW_MS
  };

  it("shows the acceptance prompt with the no-decline note and records acceptance", async () => {
    const { fetchFn, calls } = recoveryRoutes({ ...BASE_VIEW, needed: true, reason: "anchor_required", pending: PENDING }, {
      "POST /api/group/recovery/accept": () =>
        reply(200, { accepted: true, already: false, fence_id: FENCE_2, state: "applied", applied: true, joined: true, missing_acceptance: [] })
    });
    const harness = renderPanel({
      view: "recovery",
      status: parsedStatus({ recovery: { needed: true, reason: "anchor_required", pending: PENDING } }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-recovery-acceptance]")).toHaveTextContent("A recovery change includes this machine — review and accept"));
    expect(hook("[data-lf-recovery-acceptance]")).toHaveTextContent(/Accepting signs this machine/);
    expect(hook("[data-lf-recovery-acceptance]")).toHaveTextContent(/Declining a recovery change is not an action on this machine/);
    expect(hook("[data-lf-recovery-missing-acceptance]")).toHaveTextContent(/Still missing acceptance from: workshop/);
    fireEvent.click(hook("[data-lf-recovery-accept]"));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/recovery/accept")?.body).toEqual({ fence_id: FENCE_2 }));
    await waitFor(() => expect(hook("[data-lf-notice='recovery-notice']")).toHaveTextContent(/Recovery change accepted and applied\. This machine is back in the group\./));
    expect(hook("[data-lf-recovery-accepted]")).toHaveTextContent(/Acceptance recorded; the change is applied\./);
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("reports the remaining acceptances after accepting and notes an already-recorded acceptance", async () => {
    let called = 0;
    const { fetchFn } = recoveryRoutes({ ...BASE_VIEW, needed: true, reason: "anchor_required", pending: PENDING }, {
      "POST /api/group/recovery/accept": () => {
        called += 1;
        return reply(200, {
          accepted: true,
          already: called > 1,
          fence_id: FENCE_2,
          state: "awaiting_acceptance",
          applied: false,
          joined: false,
          missing_acceptance: [{ id: DEV_B, name: "attic" }]
        });
      }
    });
    renderPanel({
      view: "recovery",
      status: parsedStatus({ recovery: { needed: true, reason: "anchor_required", pending: PENDING } }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-recovery-accept]")).toBeEnabled());
    fireEvent.click(hook("[data-lf-recovery-accept]"));
    await waitFor(() => expect(hook("[data-lf-notice='recovery-notice']")).toHaveTextContent(/Acceptance recorded\. The recovery change applies once every named machine has accepted\./));
    expect(hook("[data-lf-recovery-accepted]")).toHaveTextContent(/waiting for attic\./);
    fireEvent.click(hook("[data-lf-recovery-accept]"));
    await waitFor(() => expect(hook("[data-lf-recovery-accepted]")).toHaveTextContent(/This machine had already accepted\./));
  });

  it("still shows the acceptance block from the status when the recovery read fails", async () => {
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/recovery": () => failReply(503, "storage_error"),
      "POST /api/group/recovery/accept": () => reply(200, { accepted: true, already: false, fence_id: FENCE_2, state: "applied", applied: true, joined: true, missing_acceptance: [] })
    });
    renderPanel({
      view: "recovery",
      status: parsedStatus({
        role: "member",
        admins: [DEV_B],
        recovery: { needed: true, reason: "anchor_required", pending: PENDING },
        pendingAcceptance: [{ kind: "recovery", fence_id: FENCE_2, summary: "An anchor recovery change includes this machine" }]
      }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-read-error']")).toHaveTextContent(/could not be saved or read/));
    expect(hook("[data-lf-recovery-acceptance]")).toHaveTextContent("A recovery change includes this machine — review and accept");
    fireEvent.click(hook("[data-lf-recovery-accept]"));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/recovery/accept")?.body).toEqual({ fence_id: FENCE_2 }));
    await waitFor(() => expect(hook("[data-lf-notice='recovery-notice']")).toHaveTextContent(/Recovery change accepted and applied/));
  });

  it("accepts from a status-only recovery pending acceptance when the view reports none", async () => {
    const { fetchFn, calls } = recoveryRoutes({ ...BASE_VIEW, pending: null }, {
      "POST /api/group/recovery/accept": () => reply(200, { accepted: true, already: false, fence_id: FENCE_2, state: "applied", applied: true, joined: true, missing_acceptance: [] })
    });
    renderPanel({
      view: "recovery",
      status: parsedStatus({ role: "member", admins: [DEV_B], pendingAcceptance: [{ kind: "recovery", fence_id: FENCE_2 }] }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-recovery-acceptance]")).toBeInTheDocument());
    fireEvent.click(hook("[data-lf-recovery-accept]"));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/recovery/accept")?.body).toEqual({ fence_id: FENCE_2 }));
  });

  it("names not_in_recovery when the device refuses the acceptance", async () => {
    const { fetchFn } = recoveryRoutes({ ...BASE_VIEW, needed: true, reason: "anchor_required", pending: PENDING }, {
      "POST /api/group/recovery/accept": () => failReply(409, "not_in_recovery")
    });
    renderPanel({
      view: "recovery",
      status: parsedStatus({ recovery: { needed: true, reason: "anchor_required", pending: PENDING } }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-recovery-accept]")).toBeEnabled());
    fireEvent.click(hook("[data-lf-recovery-accept]"));
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-error']")).toHaveTextContent(/This machine is not named in the pending recovery change\./));
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });
});

describe("recovery read failure", () => {
  it("shows a retryable read error while keeping the status-derived anchor facts", async () => {
    let attempts = 0;
    const { fetchFn } = makeFetch({
      "GET /api/group/recovery": () => {
        attempts += 1;
        return attempts === 1 ? failReply(503, "storage_error") : reply(200, BASE_VIEW);
      }
    });
    renderPanel({ view: "recovery", status: ADMIN, fetchFn });
    await waitFor(() => expect(hook("[data-lf-group-error='recovery-read-error']")).toHaveTextContent(/could not be saved or read/));
    expect(hook("[data-lf-recovery-anchor]")).toHaveTextContent(ANCHOR_FP);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(hook("[data-lf-recovery-head-state]")).toHaveTextContent("Verified from the local chain"));
    expect(attempts).toBe(2);
  });
});

function expectNoHostCopy(): void {
  const text = document.body.textContent ?? "";
  for (const pattern of [/host_peer_id/i, /\bgroup host\b/i, /\bgroup address\b/i, /all group machines/i, /admin pairing/i, /host[-_ ]down/i]) {
    expect(text).not.toMatch(pattern);
  }
}
