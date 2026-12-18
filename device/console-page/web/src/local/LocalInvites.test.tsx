import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEV_A,
  DEV_B,
  EXPIRES_MS,
  FENCE_2,
  GROUP_ID,
  INVITE_CODE,
  INVITE_HINTS,
  INVITE_ID,
  INVITE_URI,
  NOW_MS,
  failReply,
  makeFetch,
  parsedStatus,
  renderPanel,
  reply,
  stubClipboard
} from "./LocalGroupTestKit";

const CREATED_INVITE = {
  invite_id: INVITE_ID,
  code: INVITE_CODE,
  invite_uri: INVITE_URI,
  group_id: GROUP_ID,
  group_name: "Local",
  expected_device_id: null,
  created_ms: NOW_MS,
  expires_at_ms: EXPIRES_MS,
  epoch: 2,
  created_by: DEV_A,
  hints: INVITE_HINTS
};

const LIVE_LIST = {
  invites: [
    { id: "inv-7", state: "live", created_ms: NOW_MS - 60_000, expires_ms: EXPIRES_MS, created_by: DEV_A, expected_device_id: null, bound: false },
    { id: "inv-5", state: "cleared", created_ms: NOW_MS - 600_000, closed_ms: NOW_MS - 300_000, closed_by_fence_id: FENCE_2, reason: "fence" }
  ],
  live: 1,
  cap: 16,
  cleared: { at_ms: NOW_MS - 300_000, at_fence_id: FENCE_2, reason: "admin_add" },
  reissue_required: false,
  epoch: 2,
  hints: INVITE_HINTS
};

function hook(selector: string): HTMLElement {
  const element = document.querySelector(selector);
  if (element === null) throw new Error(`missing hook ${selector}`);
  return element as HTMLElement;
}

beforeEach(() => {
  localStorage.clear();
  sessionStorage.clear();
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("invite a machine (admin)", () => {
  it("shows a one-time code, link and bootstrap hints once, with copy and waiting copy; nothing is persisted or logged", async () => {
    const clipboard = stubClipboard();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const log = vi.spyOn(console, "log").mockImplementation(() => {});
    try {
      const { fetchFn, calls } = makeFetch({
        "GET /api/group/invites": () => reply(200, LIVE_LIST),
        "POST /api/group/invite": () => reply(200, CREATED_INVITE)
      });
      const harness = renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
      await waitFor(() => expect(screen.getByRole("heading", { name: "Invite a machine" })).toBeInTheDocument());
      await waitFor(() => expect(hook("[data-lf-invite-list]")).toHaveTextContent("inv-7"));
      fireEvent.click(hook("[data-lf-invite-create]"));
      await waitFor(() => expect(hook("[data-lf-invite-created]")).toBeInTheDocument());
      expect(calls.find((call) => call.url === "/api/group/invite")?.body).toEqual({ expires_in_s: 600 });
      expect(hook("[data-lf-invite-code]")).toHaveTextContent(INVITE_CODE);
      expect(hook("[data-lf-invite-uri]")).toHaveTextContent(INVITE_URI);
      const hints = hook("[data-lf-invite-hints]");
      expect(hints).toHaveTextContent("workshop");
      expect(hints).toHaveTextContent("100.112.30.125:7737");
      expect(hints).toHaveTextContent("attic");
      expect(hints).toHaveTextContent(/bootstrap data, not authority/);
      expect(document.body.textContent).toMatch(/Shown once — if lost, revoke and create a new one\./);
      expect(document.body.textContent).toMatch(/Share this link or code once — it works for one join and expires; any admin change clears it\./);
      expect(hook("[data-lf-invite-waiting]")).toHaveTextContent(/Waiting for the new machine to join/);
      expect(document.body.textContent).toMatch(/Expires in about 10 minutes/);
      expect(screen.getByRole("button", { name: "Create another invite" })).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
      await waitFor(() => expect(clipboard.written).toContain(INVITE_CODE));
      fireEvent.click(screen.getByRole("button", { name: "Copy link" }));
      await waitFor(() => expect(clipboard.written).toContain(INVITE_URI));
      expect(harness.onChanged).toHaveBeenCalled();
      expect(setItem).not.toHaveBeenCalled();
      expect(localStorage.length).toBe(0);
      expect(sessionStorage.length).toBe(0);
      expect(log).not.toHaveBeenCalled();
      expect(document.body.innerHTML).not.toContain("host_peer_id");
    } finally {
      clipboard.restore();
    }
  });

  it("revokes a live invite, reports it and refreshes the list", async () => {
    let revoked = false;
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/invites": () =>
        reply(
          200,
          revoked
            ? { ...LIVE_LIST, invites: LIVE_LIST.invites.filter((invite) => invite.id !== "inv-7"), live: 0 }
            : LIVE_LIST
        ),
      "POST /api/group/invites/inv-7/revoke": () => {
        revoked = true;
        return reply(200, { revoked: true, id: "inv-7", revoked_ms: NOW_MS });
      }
    });
    const harness = renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    await waitFor(() => expect(hook("[data-lf-invite-revoke='inv-7']")).toBeInTheDocument());
    fireEvent.click(hook("[data-lf-invite-revoke='inv-7']"));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/invites/inv-7/revoke")?.body).toEqual({}));
    await waitFor(() => expect(hook("[data-lf-notice='invite-notice']")).toHaveTextContent(/Invite inv-7 revoked\. Any code from it stops working\./));
    await waitFor(() => expect(document.querySelector("[data-lf-invite-revoke='inv-7']")).toBeNull());
    expect(hook("[data-lf-invite-empty]")).toHaveTextContent(/No live invites/);
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("names already_used and no_such_invite refusals when a revoke fails", async () => {
    let mode: "already_used" | "no_such_invite" = "already_used";
    const { fetchFn } = makeFetch({
      "GET /api/group/invites": () => reply(200, LIVE_LIST),
      "POST /api/group/invites/inv-7/revoke": () => failReply(409, mode)
    });
    renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    await waitFor(() => expect(hook("[data-lf-invite-revoke='inv-7']")).toBeInTheDocument());
    fireEvent.click(hook("[data-lf-invite-revoke='inv-7']"));
    await waitFor(() => expect(hook("[data-lf-group-error='invite-error']")).toHaveTextContent(/That invite was already used; it cannot be revoked\./));
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    mode = "no_such_invite";
    fireEvent.click(hook("[data-lf-invite-revoke='inv-7']"));
    await waitFor(() => expect(hook("[data-lf-group-error='invite-error']")).toHaveTextContent(/That invite no longer exists\. Refresh the list\./));
  });

  it("shows the reissue warning verbatim after an admin change cleared invites", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/invites": () =>
        reply(200, { ...LIVE_LIST, live: 0, invites: [], cleared: { at_ms: NOW_MS - 300_000, at_fence_id: FENCE_2, reason: "admin_add" }, reissue_required: true })
    });
    renderPanel({
      view: "add",
      status: parsedStatus({
        admins: [DEV_A],
        inviteReissueRequired: true,
        invites: { live: 0, clearedAtMs: NOW_MS - 300_000, clearedByFenceId: FENCE_2, clearedReason: "admin_add" }
      }),
      fetchFn
    });
    const warning = hook("[data-lf-warning='invite-reissue']");
    expect(warning).toHaveTextContent("An admin change cleared the outstanding invite codes. Reissue them.");
    expect(warning).toHaveTextContent(/Cleared at/);
    expect(warning).toHaveTextContent(/fence 222222222222/);
    await waitFor(() => expect(hook("[data-lf-invite-empty]")).toHaveTextContent(/No live invites/));
  });

  it("warns when an admin change is pending, with the one-change-at-a-time sentence and the proposals link", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/invites": () => reply(200, { ...LIVE_LIST, live: 0, invites: [] }),
      "GET /api/group/proposals": () => reply(200, { proposals: [], incoming: [], pending_proposals: 0 })
    });
    renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A], sync: { pendingProposals: 1 } }), fetchFn });
    const warning = hook("[data-lf-warning='invite-pending-admin']");
    expect(warning).toHaveTextContent(
      "Finish one admin change before starting another; a new admin change clears invites and may drop in-flight token/invite ops."
    );
    fireEvent.click(within(warning).getByRole("button", { name: "Review pending admin changes" }));
    expect(screen.getByRole("heading", { name: "Pending admin changes" })).toBeInTheDocument();
  });

  it("refuses to create at the live-invite cap", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/invites": () => reply(200, { ...LIVE_LIST, live: 16, cap: 16 })
    });
    renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A], invites: { live: 16, cap: 16 } }), fetchFn });
    await waitFor(() => expect(hook("[data-lf-invite-cap]")).toHaveTextContent(/Live invite cap reached \(16 of 16\)/));
    expect(hook("[data-lf-invite-create]")).toBeDisabled();
  });

  it("shows a failed invite list read with Retry and recovers on retry", async () => {
    let attempts = 0;
    const { fetchFn, calls } = makeFetch({
      "GET /api/group/invites": () => {
        attempts += 1;
        return attempts === 1 ? failReply(503, "storage_error") : reply(200, LIVE_LIST);
      }
    });
    renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    await waitFor(() => expect(hook("[data-lf-group-error='invites-read-error']")).toHaveTextContent(/could not be saved or read/));
    fireEvent.click(within(hook("[data-lf-group-error='invites-read-error']")).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(hook("[data-lf-invite-list]")).toHaveTextContent("inv-7"));
    expect(calls.filter((call) => call.url === "/api/group/invites")).toHaveLength(2);
  });

  it("explains when an invite carried no bootstrap hints and when only this machine is listed", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/invites": () => reply(200, { ...LIVE_LIST, reissue_required: false }),
      "POST /api/group/invite": () =>
        reply(200, {
          ...CREATED_INVITE,
          hints: { peers: [{ id: DEV_A, name: "workshop", addresses: [], broker: null }], broker: null }
        })
    });
    renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    await waitFor(() => expect(hook("[data-lf-invite-list]")).toHaveTextContent("inv-7"));
    fireEvent.click(hook("[data-lf-invite-create]"));
    await waitFor(() => expect(hook("[data-lf-invite-hints]")).toHaveTextContent(/Add another bootstrap hint from a member if this machine sleeps/));
    expect(hook("[data-lf-invite-hints]")).toHaveTextContent(/no direct address listed/);
  });

  it("falls back honestly when the browser has no clipboard", async () => {
    const { fetchFn } = makeFetch({
      "GET /api/group/invites": () => reply(200, { ...LIVE_LIST, invites: [], live: 0 }),
      "POST /api/group/invite": () => reply(200, CREATED_INVITE)
    });
    renderPanel({ view: "add", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    await waitFor(() => expect(hook("[data-lf-invite-empty]")).toBeInTheDocument());
    fireEvent.click(hook("[data-lf-invite-create]"));
    await waitFor(() => expect(hook("[data-lf-invite-code]")).toHaveTextContent(INVITE_CODE));
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    await waitFor(() => expect(screen.getByText(/Copy is not available in this browser — select the text and copy it\./)).toBeInTheDocument());
  });

  it("gates the invite sheet for members and reads nothing", async () => {
    const { fetchFn, calls } = makeFetch({});
    renderPanel({ view: "add", status: parsedStatus({ role: "member", admins: [DEV_B] }), fetchFn });
    expect(hook("[data-lf-gated-note]")).toHaveTextContent(/Only a group admin can create or revoke invites\. An admin can do this\./);
    expect(document.querySelector("[data-lf-invite-create]")).toBeNull();
    expect(calls).toHaveLength(0);
  });
});
