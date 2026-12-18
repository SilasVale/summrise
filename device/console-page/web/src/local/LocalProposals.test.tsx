import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ANCHOR_FP,
  ANCHOR_PUB,
  DEV_A,
  DEV_B,
  DEV_C,
  EXPIRES_MS,
  FENCE_1,
  FENCE_2,
  GROUP_ID,
  NOW_MS,
  failReply,
  makeFetch,
  parsedStatus,
  renderPanel,
  reply,
  stubClipboard
} from "./LocalGroupTestKit";

const P1 = "8".repeat(64);
const P2 = "9".repeat(64);
const P3 = "7".repeat(64);
const P4 = "6".repeat(64);
const P5 = "5".repeat(64);
const IMPORT_BLOB = "c2lnbmVkLXJlcGx5LWJsb2I";

function hook(selector: string): HTMLElement {
  const element = document.querySelector(selector);
  if (element === null) throw new Error(`missing hook ${selector}`);
  return element as HTMLElement;
}

function row(id: string): HTMLElement {
  return hook(`[data-lf-proposal-row='${id}']`);
}

function proposal(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    proposal_id: P1,
    kind: "admin_add",
    fence_id: FENCE_2,
    generation: 5,
    base_fence_id: FENCE_1,
    summary: "Promote attic to admin",
    target_device_id: DEV_B,
    target_name: "attic",
    proposed_by: DEV_A,
    created_ms: NOW_MS - 60_000,
    expires_ms: EXPIRES_MS,
    state: "pending_signatures",
    required_signers: [DEV_A, DEV_B, DEV_C],
    collected_signers: [DEV_A],
    missing_signers: [DEV_B, DEV_C],
    target_accepted: false,
    needs_my_signature: true,
    needs_my_acceptance: false,
    signable: true,
    blocked_reason: null,
    pairing_code: null,
    ...overrides
  };
}

function listReply(rows: Record<string, unknown>[], incoming: Record<string, unknown>[] = []) {
  return () => reply(200, { proposals: rows, incoming, pending_proposals: rows.length, observed_ms: NOW_MS });
}

const ADMIN = parsedStatus({ admins: [DEV_A, DEV_B, DEV_C] });
const MEMBER = parsedStatus({ role: "member", admins: [DEV_B] });

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("admin pending changes list", () => {
  it("renders pending, applied, expired and withdrawn states with signatures and target acceptance", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([
        proposal(),
        proposal({
          proposal_id: P2,
          summary: "Remove loft from admins",
          kind: "admin_remove",
          target_device_id: DEV_C,
          target_name: "loft",
          state: "pending_acceptance",
          required_signers: [DEV_A, DEV_B],
          collected_signers: [DEV_A, DEV_B],
          missing_signers: [],
          target_accepted: false,
          needs_my_signature: false
        }),
        proposal({
          proposal_id: P3,
          summary: "Promote attic to admin",
          state: "applied",
          required_signers: [DEV_A],
          collected_signers: [DEV_A],
          missing_signers: [],
          target_accepted: true,
          needs_my_signature: false
        }),
        proposal({
          proposal_id: P4,
          summary: "Leave admin role",
          kind: "admin_leave",
          state: "expired",
          expires_ms: NOW_MS - 60_000,
          needs_my_signature: false,
          missing_signers: [DEV_B]
        }),
        proposal({
          proposal_id: P5,
          summary: "Rename group",
          kind: "settings_rename",
          state: "withdrawn",
          needs_my_signature: false
        })
      ])
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(hook("[data-lf-proposal-list]").querySelectorAll("li")).toHaveLength(5));
    expect(screen.getByRole("heading", { name: "Pending admin changes" })).toBeInTheDocument();
    expect(hook("[data-lf-warning='proposals-one-at-a-time']")).toHaveTextContent(
      "Finish one admin change before starting another; a second conflicting change at the same generation requires anchor recovery. A change is already pending (2); finish it before starting another."
    );

    const first = row(P1);
    expect(first).toHaveTextContent("Waiting for signatures");
    expect(first).toHaveTextContent("attic, loft");
    expect(first).toHaveTextContent("Waiting for another admin: attic and loft.");
    expect(within(first).getByRole("button", { name: "Sign" })).toBeEnabled();
    expect(within(first).getByRole("button", { name: "Withdraw" })).toBeEnabled();
    expect(within(first).getByRole("button", { name: "Export for an offline admin" })).toBeEnabled();

    const second = row(P2);
    expect(second).toHaveTextContent("Waiting for target acceptance");
    expect(second).toHaveTextContent(/Target did not accept|Waiting for loft to accept/);
    expect(second).toHaveTextContent("Waiting for loft to accept on their machine.");
    expect(within(second).queryByRole("button", { name: "Sign" })).toBeNull();
    expect(within(second).getByRole("button", { name: "Withdraw" })).toBeEnabled();

    const applied = row(P3);
    expect(applied).toHaveTextContent("Applied");
    expect(applied).toHaveAttribute("data-lf-proposal-state", "applied");
    expect(within(applied).queryByRole("button", { name: "Sign" })).toBeNull();
    expect(within(applied).queryByRole("button", { name: "Withdraw" })).toBeNull();

    const expired = row(P4);
    expect(expired).toHaveTextContent("Expired");
    expect(expired).toHaveTextContent(/Expired at/);
    expect(within(expired).queryByRole("button", { name: "Sign" })).toBeNull();
    expect(within(expired).queryByRole("button", { name: "Withdraw" })).toBeNull();

    const withdrawn = row(P5);
    expect(withdrawn).toHaveTextContent("Withdrawn");
    expect(within(withdrawn).queryByRole("button", { name: "Sign" })).toBeNull();
  });

  it("shows the empty state and the pairing-code note on a proposal that carries one", async () => {
    const empty = renderPanel({
      view: "proposals",
      status: ADMIN,
      fetchFn: makeFetch({ "GET /api/group/proposals": listReply([]) }).fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-proposal-empty]")).toHaveTextContent(/No pending admin changes\./));
    empty.unmount();
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal({ state: "pending_acceptance", pairing_code: "ABCD-2345", needs_my_signature: false })])
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(row(P1)).toHaveTextContent("ABCD-2345"));
    expect(row(P1)).toHaveTextContent(/finds the request only; it does not grant admin/);
  });
});

describe("sign and withdraw", () => {
  it("signs, reports waiting for the other admin, and never paints Applied before the device does", async () => {
    let signed = false;
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/proposals": () =>
        listReply([
          proposal({
            collected_signers: signed ? [DEV_A, DEV_B] : [DEV_A],
            missing_signers: signed ? [DEV_C] : [DEV_B, DEV_C]
          })
        ])(),
      [`POST /api/group/proposals/${P1}/sign`]: () => {
        signed = true;
        return reply(200, {
          signed: true,
          proposal_id: P1,
          state: "pending_signatures",
          collected_signers: [DEV_A, DEV_B],
          missing_signers: [DEV_C],
          target_accepted: false,
          applied: false
        });
      }
    });
    const harness = renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(row(P1)).toHaveTextContent("Waiting for another admin: attic and loft."));
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Sign" }));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent(/Signature recorded\. Waiting for another admin: loft\./));
    expect(calls.find((call) => call.url === `/api/group/proposals/${P1}/sign`)?.body).toEqual({});
    expect(hook("[data-lf-notice='proposals-notice']").textContent).not.toMatch(/applied/i);
    await waitFor(() => expect(row(P1)).toHaveTextContent("Waiting for another admin: loft."));
    expect(row(P1)).toHaveAttribute("data-lf-proposal-state", "pending_signatures");
    expect(row(P1)).not.toHaveTextContent("Applied");
    expect(harness.onChanged).toHaveBeenCalled();
    expectNoAdminHostCopy();
  });

  it("claims applied only when the device's answer says applied", async () => {
    let applied = false;
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": () =>
        listReply([proposal({ state: applied ? "applied" : "pending_signatures", target_accepted: applied, missing_signers: applied ? [] : [DEV_B, DEV_C], needs_my_signature: !applied })])(),
      [`POST /api/group/proposals/${P1}/sign`]: () => {
        applied = true;
        return reply(200, {
          signed: true,
          proposal_id: P1,
          state: "applied",
          collected_signers: [DEV_A, DEV_B, DEV_C],
          missing_signers: [],
          target_accepted: true,
          applied: true
        });
      }
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(row(P1)).toHaveTextContent("Waiting for signatures"));
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Sign" }));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent(/Signature recorded and the device applied the change/));
    await waitFor(() => expect(row(P1)).toHaveTextContent("Applied"));
    expect(row(P1)).toHaveAttribute("data-lf-proposal-state", "applied");
  });

  it("waits for the target's acceptance when the signature leaves acceptance pending", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal({ target_accepted: false, required_signers: [DEV_A], collected_signers: [DEV_A], missing_signers: [] })]),
      [`POST /api/group/proposals/${P1}/sign`]: () =>
        reply(200, {
          signed: true,
          proposal_id: P1,
          state: "pending_acceptance",
          collected_signers: [DEV_A],
          missing_signers: [],
          target_accepted: false,
          applied: false
        })
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(row(P1)).toHaveTextContent("Waiting for signatures"));
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Sign" }));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent(/Signature recorded\. Waiting for attic to accept\./));
  });

  it("disables the Sign button while the request is in flight and never posts twice", async () => {
    let release: (response: Response) => void = () => undefined;
    const pending = new Promise<Response>((resolve) => {
      release = resolve;
    });
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/proposals": listReply([proposal()]),
      [`POST /api/group/proposals/${P1}/sign`]: () => pending
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Sign" })).toBeEnabled());
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Sign" }));
    await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Signing…" })).toBeDisabled());
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Signing…" }));
    expect(calls.filter((call) => call.url.endsWith("/sign"))).toHaveLength(1);
    await act(async () => {
      release(reply(200, { signed: true, proposal_id: P1, state: "pending_signatures", applied: false, missing_signers: [DEV_B, DEV_C], target_accepted: false }));
    });
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toBeInTheDocument());
  });

  it("withdraws a proposal and reports that no change was applied", async () => {
    let withdrawn = false;
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/proposals": () => listReply([proposal({ state: withdrawn ? "withdrawn" : "pending_signatures", needs_my_signature: !withdrawn })])(),
      [`POST /api/group/proposals/${P1}/withdraw`]: () => {
        withdrawn = true;
        return reply(200, { withdrawn: true, proposal_id: P1 });
      }
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Withdraw" })).toBeEnabled());
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Withdraw" }));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent("Proposal withdrawn. No change was applied."));
    expect(calls.find((call) => call.url.endsWith("/withdraw"))?.body).toEqual({});
    await waitFor(() => expect(row(P1)).toHaveTextContent("Withdrawn"));
    expect(hook("[data-lf-notice='proposals-notice']").textContent).not.toMatch(/applied\b(?!\.)/i);
  });

  it("names already_published when a withdrawal is refused", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal()]),
      [`POST /api/group/proposals/${P1}/withdraw`]: () => failReply(409, "already_published")
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Withdraw" })).toBeEnabled());
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Withdraw" }));
    await waitFor(() => expect(hook("[data-lf-group-error='proposals-error']")).toHaveTextContent(/already published; it cannot be withdrawn/));
  });

  it("disables a blocked proposal's actions and explains the block", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal({ blocked_reason: "fence_advanced", signable: false })])
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(row(P1)).toHaveTextContent("Blocked: the group moved past this change; propose it again."));
    expect(within(row(P1)).getByRole("button", { name: "Sign" })).toBeDisabled();
    expect(within(row(P1)).getByRole("button", { name: "Withdraw" })).toBeDisabled();
    expect(within(row(P1)).getByRole("button", { name: "Export for an offline admin" })).toBeDisabled();
  });
});

describe("offline blob export and import", () => {
  it("exports a blob for an offline admin, offers copy, and stores/logs nothing", async () => {
    const clipboard = stubClipboard();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const log = vi.spyOn(console, "log").mockImplementation(() => {});
    try {
      const { fetchFn, calls } = makeFetch({
        "GET /api/group/proposals": listReply([proposal()]),
        "POST /api/group/proposals/export": () => reply(200, { proposal_id: P1, blob: "ZXhwb3J0ZWQtYmxvYg" })
      });
      renderPanel({ view: "proposals", status: ADMIN, fetchFn });
      await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Export for an offline admin" })).toBeEnabled());
      fireEvent.click(within(row(P1)).getByRole("button", { name: "Export for an offline admin" }));
      await waitFor(() => expect(hook("[data-lf-proposal-exported]")).toBeInTheDocument());
      expect(calls.find((call) => call.url === "/api/group/proposals/export")?.body).toEqual({ proposal_id: P1 });
      expect(document.querySelector("[data-lf-proposal-blob]")).toHaveValue("ZXhwb3J0ZWQtYmxvYg");
      expect(document.body.textContent).toMatch(/Send this blob to an offline admin\./);
      expect(document.body.textContent).toMatch(/The page never inspects the blob/);
      fireEvent.click(screen.getByRole("button", { name: "Copy blob" }));
      await waitFor(() => expect(clipboard.written).toEqual(["ZXhwb3J0ZWQtYmxvYg"]));
      expect(setItem).not.toHaveBeenCalled();
      expect(localStorage.length).toBe(0);
      expect(log).not.toHaveBeenCalled();
    } finally {
      clipboard.restore();
    }
  });

  it("degrades honestly when the export endpoint is not on this build", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal()]),
      "POST /api/group/proposals/export": () => failReply(404, "no_route")
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Export for an offline admin" })).toBeEnabled());
    fireEvent.click(within(row(P1)).getByRole("button", { name: "Export for an offline admin" }));
    await waitFor(() => expect(hook("[data-lf-group-error='proposals-error']")).toHaveTextContent(/The group service is not available on this build yet\. Nothing was changed\./));
  });

  it("imports a signed reply, merges the signatures and reports the waiting state", async () => {
    let merged = false;
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/proposals": () =>
        listReply([
          proposal({
            collected_signers: merged ? [DEV_A, DEV_B] : [DEV_A],
            missing_signers: merged ? [DEV_C] : [DEV_B, DEV_C]
          })
        ])(),
      "POST /api/group/proposals/import": () => {
        merged = true;
        return reply(200, {
          proposal_id: P1,
          state: "pending_signatures",
          collected_signers: [DEV_A, DEV_B],
          missing_signers: [DEV_C],
          target_accepted: false,
          applied: false
        });
      }
    });
    const harness = renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    const importButton = () => hook("[data-lf-proposal-import]") as HTMLButtonElement;
    await waitFor(() => expect(importButton()).toBeDisabled());
    fireEvent.change(screen.getByLabelText("Signed reply blob"), { target: { value: ` ${IMPORT_BLOB} ` } });
    expect(importButton()).toBeEnabled();
    fireEvent.click(importButton());
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/proposals/import")?.body).toEqual({ blob: IMPORT_BLOB }));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent(/Signed reply imported\. Waiting for another admin: loft\./));
    await waitFor(() => expect(row(P1)).toHaveTextContent("Waiting for another admin: loft."));
    expect(hook("[data-lf-notice='proposals-notice']").textContent).not.toMatch(/applied/i);
    expect(screen.getByLabelText("Signed reply blob")).toHaveValue("");
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("reports an applied import only when the answer says applied", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal()]),
      "POST /api/group/proposals/import": () =>
        reply(200, { proposal_id: P1, state: "applied", collected_signers: [DEV_A, DEV_B, DEV_C], missing_signers: [], target_accepted: true, applied: true })
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed reply blob"), { target: { value: IMPORT_BLOB } });
    fireEvent.click(hook("[data-lf-proposal-import]"));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent(/Signed reply imported and the device applied the change/));
  });

  it("names invalid_blob and fence_advanced refusals", async () => {
    let mode: "invalid_blob" | "fence_advanced" = "invalid_blob";
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal()]),
      "POST /api/group/proposals/import": () => failReply(409, mode)
    });
    renderPanel({ view: "proposals", status: ADMIN, fetchFn });
    fireEvent.change(screen.getByLabelText("Signed reply blob"), { target: { value: IMPORT_BLOB } });
    fireEvent.click(hook("[data-lf-proposal-import]"));
    await waitFor(() => expect(hook("[data-lf-group-error='proposals-error']")).toHaveTextContent(/That is not a valid signed reply blob\. Nothing was imported\./));
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    mode = "fence_advanced";
    fireEvent.change(screen.getByLabelText("Signed reply blob"), { target: { value: IMPORT_BLOB } });
    fireEvent.click(hook("[data-lf-proposal-import]"));
    await waitFor(() => expect(hook("[data-lf-group-error='proposals-error']")).toHaveTextContent(/The group changed since this admin change was created/));
  });
});

describe("target acceptance", () => {
  const PENDING_ENTRY = {
    kind: "admin_add",
    proposal_id: P1,
    fence_id: FENCE_2,
    from_device_id: DEV_B,
    from_name: "attic",
    target_device_id: DEV_A,
    expires_at_ms: EXPIRES_MS,
    summary: "attic asked to make this machine an admin"
  };

  it("shows the pending acceptance prompt from the status and accepts with POST /accept", async () => {
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/proposals": listReply([], []),
      "POST /api/group/accept": () =>
        reply(200, { accepted: true, proposal_id: P1, fence_id: FENCE_2, state: "pending_signatures", target_accepted: true, applied: false })
    });
    const harness = renderPanel({
      view: "proposals",
      status: parsedStatus({ role: "member", admins: [DEV_B], pendingAcceptance: [PENDING_ENTRY] }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-incoming-acceptance]")).toHaveTextContent("attic asked to make this machine an admin"));
    expect(hook("[data-lf-incoming-acceptance]")).toHaveTextContent(/the change applies only after the admins/);
    expect(hook("[data-lf-incoming-acceptance]")).toHaveTextContent(/pairing code only finds the request — it does not grant admin/);
    fireEvent.click(hook(`[data-lf-proposal-accept='${P1}']`));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/accept")?.body).toEqual({ proposal_id: P1 }));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent(/Acceptance recorded\. This machine is not an admin until the remaining admins sign/));
    expect(hook("[data-lf-notice='proposals-notice']").textContent).not.toMatch(/is now an admin/i);
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("declines with POST /proposals/:id/decline and reports that no role changed", async () => {
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/proposals": listReply([], []),
      [`POST /api/group/proposals/${P1}/decline`]: () => reply(200, { declined: true, proposal_id: P1, state: "declined" })
    });
    renderPanel({
      view: "proposals",
      status: parsedStatus({ role: "member", admins: [DEV_B], pendingAcceptance: [PENDING_ENTRY] }),
      fetchFn
    });
    await waitFor(() => expect(hook(`[data-lf-proposal-decline='${P1}']`)).toBeEnabled());
    fireEvent.click(hook(`[data-lf-proposal-decline='${P1}']`));
    await waitFor(() => expect(calls.find((call) => call.url === `/api/group/proposals/${P1}/decline`)?.body).toEqual({}));
    await waitFor(() => expect(hook("[data-lf-notice='proposals-notice']")).toHaveTextContent("Promotion declined. No role changed; an admin can propose again."));
  });

  it("also builds the prompt from the proposals incoming rows when the status carries none", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply(
        [],
        [
          proposal({
            proposal_id: P2,
            target_device_id: DEV_A,
            target_name: "workshop",
            proposed_by: DEV_B,
            summary: "Promote workshop to admin",
            needs_my_acceptance: true,
            needs_my_signature: false
          })
        ]
      )
    });
    renderPanel({ view: "proposals", status: MEMBER, fetchFn });
    await waitFor(() => expect(hook("[data-lf-incoming-acceptance]")).toHaveTextContent("attic asked to make this machine an admin"));
    expect(hook(`[data-lf-proposal-accept='${P2}']`)).toBeEnabled();
  });

  it("keeps the acceptance prompt visible when the proposals read fails, with Retry", async () => {
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/proposals": () => failReply(503, "storage_error")
    });
    renderPanel({
      view: "proposals",
      status: parsedStatus({ role: "member", admins: [DEV_B], pendingAcceptance: [PENDING_ENTRY] }),
      fetchFn
    });
    await waitFor(() => expect(hook("[data-lf-group-error='proposals-read-error']")).toHaveTextContent(/could not be saved or read/));
    expect(hook("[data-lf-incoming-acceptance]")).toHaveTextContent("attic asked to make this machine an admin");
    expect(hook("[data-lf-proposal-accept]")).toBeEnabled();
    fireEvent.click(within(hook("[data-lf-group-error='proposals-read-error']")).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(calls.filter((call) => call.url === "/api/group/proposals")).toHaveLength(2));
  });

  it("gates the admin actions for members and shows the no-pending note", async () => {
    const { fetchFn } = makeFetch({ "GET /api/group/proposals": listReply([], []) });
    renderPanel({ view: "proposals", status: MEMBER, fetchFn });
    await waitFor(() => expect(hook("[data-lf-gated-note]")).toHaveTextContent(/No admin changes need this machine/));
    expect(hook("[data-lf-gated-note]")).toHaveTextContent(/Only a group admin can sign or withdraw admin changes\. An admin can do this\./);
    expect(document.querySelector("[data-lf-proposal-import]")).toBeNull();
    expect(document.querySelector("[data-lf-proposal-list]")).toBeNull();
  });

  it("treats a member's 403 admin_required list read as no visible admin changes, not an error", async () => {
    const { fetchFn, calls } = makeFetch({ "GET /api/group/proposals": () => failReply(403, "admin_required") });
    renderPanel({ view: "proposals", status: MEMBER, fetchFn });
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(hook("[data-lf-gated-note]")).toHaveTextContent(/No admin changes need this machine/);
    expect(document.querySelector("[data-lf-group-error='proposals-read-error']")).toBeNull();
  });
});

describe("deadlock and recovery-paused states", () => {
  const CONFLICT = {
    generation: 5,
    base_fence_id: FENCE_1,
    observed_ms: NOW_MS,
    resolution: "anchor_recovery",
    candidates: [
      { record_id: P1, reason: "admin.remove", target_device_id: DEV_B, eligible_signers: [DEV_A, DEV_C], observed_ms: NOW_MS },
      { record_id: P2, reason: "admin.add", target_device_id: DEV_C, eligible_signers: [DEV_A, DEV_B, DEV_C], observed_ms: NOW_MS }
    ]
  };
  const RECOVERY_VIEW = {
    needed: true,
    reason: "admin_conflict",
    anchor: { configured: true, pubkey: ANCHOR_PUB, fingerprint: ANCHOR_FP },
    head: { fence_id: FENCE_1, generation: 4, epoch: 2, group_id: GROUP_ID, group_name: "Local", verified: true },
    conflict: CONFLICT,
    pending: null,
    last_recovery: null
  };

  it("shows the deadlock with candidates, pauses every admin action and opens Recovery", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal({ needs_my_signature: true })]),
      "GET /api/group/recovery": () => reply(200, RECOVERY_VIEW)
    });
    renderPanel({
      view: "proposals",
      status: parsedStatus({ admins: [DEV_A, DEV_B, DEV_C], sync: { state: "stale", adminConflict: CONFLICT }, recovery: { needed: true, reason: "admin_conflict" } }),
      fetchFn
    });
    const conflict = hook("[data-lf-admin-conflict]");
    expect(conflict).toHaveTextContent(/two valid admin changes conflict/);
    expect(conflict).toHaveTextContent(/The group stays at the previous state; admin changes are paused until an anchor-signed recovery change resolves the conflict/);
    expect(conflict).toHaveTextContent(/Changes and invites carried by the retracted admin change were dropped and must be reissued/);
    expect(conflict).toHaveTextContent(P1);
    expect(conflict).toHaveTextContent("admin.remove");
    expect(conflict).toHaveTextContent("admin.add");
    expect(conflict).toHaveTextContent(/eligible signers: workshop, loft/);
    expect(conflict).toHaveTextContent("Anchor-signed recovery change only");
    await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Sign" })).toBeDisabled());
    expect(within(row(P1)).getByRole("button", { name: "Withdraw" })).toBeDisabled();
    expect(within(row(P1)).getByRole("button", { name: "Export for an offline admin" })).toBeDisabled();
    expect(hook("[data-lf-proposal-import]")).toBeDisabled();
    expect(document.querySelector("[data-lf-warning='proposals-one-at-a-time']")).toBeNull();
    fireEvent.click(within(conflict).getByRole("button", { name: "Open Recovery" }));
    await waitFor(() => expect(hook("[data-lf-recovery]")).toBeInTheDocument());
    expect(hook("[data-lf-recovery]")).toHaveTextContent(/Admin changes are paused/);
    expectNoAdminHostCopy();
  });

  it("says the conflict cannot be resolved by the anchor when no anchor is on record", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([]),
      "GET /api/group/recovery": () => reply(200, { ...RECOVERY_VIEW, anchor: { configured: false, pubkey: null, fingerprint: null } })
    });
    renderPanel({
      view: "proposals",
      status: parsedStatus({
        admins: [DEV_A, DEV_B, DEV_C],
        anchor: { configured: false, pubkey: null, fingerprint: null },
        sync: { state: "stale", adminConflict: CONFLICT },
        recovery: { needed: true, reason: "admin_conflict" }
      }),
      fetchFn
    });
    const conflict = hook("[data-lf-admin-conflict]");
    expect(hook("[data-lf-warning='no-anchor-conflict']")).toHaveTextContent(
      "No recovery anchor is on record. This conflict cannot be resolved by the anchor — restore from backup or create a new group."
    );
    expect(within(conflict).queryByRole("button", { name: "Open Recovery" })).toBeNull();
  });

  it("shows recovery-needed (non-conflict) as a paused state with the Open Recovery next step", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([proposal()]),
      "GET /api/group/recovery": () => reply(200, { ...RECOVERY_VIEW, conflict: null, reason: "anchor_required", needed: true })
    });
    renderPanel({
      view: "proposals",
      status: parsedStatus({
        admins: [DEV_A, DEV_B, DEV_C],
        recovery: { needed: true, reason: "anchor_required" }
      }),
      fetchFn
    });
    const warning = hook("[data-lf-warning='proposals-recovery-needed']");
    expect(warning).toHaveTextContent(/Recovery needed\./);
    expect(warning).toHaveTextContent(/This admin change needs the offline recovery anchor/);
    await waitFor(() => expect(within(row(P1)).getByRole("button", { name: "Sign" })).toBeDisabled());
    fireEvent.click(within(warning).getByRole("button", { name: "Open Recovery" }));
    await waitFor(() => expect(hook("[data-lf-recovery]")).toBeInTheDocument());
  });

  it("notes a pending recovery acceptance that belongs under Recovery", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/proposals": listReply([]),
      "GET /api/group/recovery": () =>
        reply(200, {
          ...RECOVERY_VIEW,
          conflict: null,
          reason: "anchor_required",
          pending: { fence_id: FENCE_2, state: "awaiting_acceptance", needs_my_acceptance: true, missing_acceptance: [{ id: DEV_A, name: "workshop" }], imported_ms: NOW_MS }
        })
    });
    renderPanel({
      view: "proposals",
      status: parsedStatus({
        role: "member",
        admins: [DEV_B],
        recovery: { needed: true, reason: "anchor_required", pending: { fence_id: FENCE_2, state: "awaiting_acceptance", needs_my_acceptance: true, missing_acceptance: [{ id: DEV_A, name: "workshop" }] } }
      }),
      fetchFn
    });
    expect(hook("[data-lf-warning='proposals-recovery-pending']")).toHaveTextContent(/A recovery change includes this machine — review and accept it under Recovery/);
    fireEvent.click(within(hook("[data-lf-warning='proposals-recovery-pending']")).getByRole("button", { name: "Open Recovery" }));
    await waitFor(() => expect(hook("[data-lf-recovery]")).toBeInTheDocument());
    expect(hook("[data-lf-recovery-acceptance]")).toHaveTextContent("A recovery change includes this machine — review and accept");
  });
});

function expectNoAdminHostCopy(): void {
  const text = document.body.textContent ?? "";
  for (const pattern of [/host_peer_id/i, /\bgroup host\b/i, /\bgroup address\b/i, /all group machines/i, /admin pairing/i]) {
    expect(text).not.toMatch(pattern);
  }
}
