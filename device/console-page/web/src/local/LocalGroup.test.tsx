import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ANCHOR_FP,
  ANCHOR_PUB,
  DEV_A,
  DEV_B,
  DEV_C,
  EXPIRES_MS,
  FENCE_2,
  GROUP_ID,
  INVITE_CODE,
  INVITE_URI,
  NOW_MS,
  failReply,
  leftStatus,
  localOnlyStatus,
  makeFetch,
  parsedStatus,
  rawStatus,
  removedStatus,
  renderOnboarding,
  renderPanel,
  reply,
  stubClipboard
} from "./LocalGroupTestKit";

const BANNED = [
  /host_peer_id/i,
  /host-peer-id/i,
  /\bgroup host\b/i,
  /\bgroup address\b/i,
  /\bhost address\b/i,
  /all group machines/i,
  /MCP \(all machines\)/i,
  /any machine in (?:the|your) group/i,
  /host[-_ ]down/i,
  /host unreachable/i,
  /group unreachable/i,
  /admin pairing/i,
  /group_host_required/i,
  /\/mcp\/:device/i
];

/** No retired host-shaped copy or attribute may appear anywhere on the page. */
function expectNoHostCopy(): void {
  const text = document.body.textContent ?? "";
  for (const pattern of BANNED) expect(text).not.toMatch(pattern);
  const html = document.body.innerHTML;
  expect(html).not.toMatch(/host_peer_id/i);
  expect(html).not.toMatch(/host-peer-id/i);
  expect(html).not.toMatch(/data-lf-host-down/i);
  expect(html).not.toMatch(/data-lf-group-address/i);
}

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

describe("onboarding", () => {
  it("offers the three hostless choices with hostless copy and no retired host surface", () => {
    const harness = renderOnboarding();
    expect(screen.getByRole("heading", { name: "This machine is ready" })).toBeInTheDocument();
    expect(document.body.textContent).toMatch(/private group of your own machines — admins approve changes together/);
    expect(document.body.textContent).toMatch(/invite link or code from an admin/);
    fireEvent.click(screen.getByRole("button", { name: "Use this machine only" }));
    fireEvent.click(screen.getByRole("button", { name: "Create a group" }));
    fireEvent.click(screen.getByRole("button", { name: "Join a group" }));
    expect(harness.onUseAlone).toHaveBeenCalledTimes(1);
    expect(harness.onCreate).toHaveBeenCalledTimes(1);
    expect(harness.onJoin).toHaveBeenCalledTimes(1);
    expectNoHostCopy();
  });
});

describe("local-only group panel", () => {
  it("shows the three choices, the recovery-anchor note and the recovery import entry", () => {
    const { fetchFn, calls } = makeFetch({});
    renderPanel({ view: "group", status: localOnlyStatus(), fetchFn });
    expect(screen.getByRole("heading", { name: "This machine is not in a group" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Use this machine only" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create a group" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Join a group" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Import signed recovery change" })).toBeInTheDocument();
    expect(document.body.textContent).toMatch(/A group needs a recovery anchor/);
    expect(document.body.textContent).toMatch(/Losing the anchor removes break-glass recovery/);
    expect(document.body.textContent).toMatch(/anchor compromise is root compromise/);
    expect(hook("[data-lf-anchor-note]")).toBeInTheDocument();
    expect(document.querySelector("[data-lf-group-id]")).toBeNull();
    expect(document.querySelector("[data-lf-member-list]")).toBeNull();
    expect(calls).toHaveLength(0);
    expectNoHostCopy();
  });

  it("navigates to create and join forms from the choices", () => {
    const { fetchFn } = makeFetch({});
    renderPanel({ view: "group", status: localOnlyStatus(), fetchFn });
    fireEvent.click(screen.getByRole("button", { name: "Create a group" }));
    expect(screen.getByRole("heading", { name: "Create a group" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    fireEvent.click(screen.getByRole("button", { name: "Join a group" }));
    expect(screen.getByRole("heading", { name: "Join a group" })).toBeInTheDocument();
  });
});

describe("create a group (anchor required)", () => {
  it("keeps submit disabled until a name and a valid 64-hex anchor public key are present", () => {
    const { fetchFn, calls } = makeFetch({});
    renderPanel({ view: "create", status: localOnlyStatus(), fetchFn });
    const submit = screen.getByRole("button", { name: "Create group" });
    expect(submit).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Group name"), { target: { value: "Home" } });
    expect(submit).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Recovery anchor public key"), { target: { value: "abc123" } });
    expect(submit).toBeDisabled();
    expect(hook("[data-lf-anchor-invalid]")).toHaveTextContent("That is not a 64-hex recovery anchor public key");
    fireEvent.change(screen.getByLabelText("Recovery anchor public key"), { target: { value: ANCHOR_PUB } });
    expect(submit).toBeEnabled();
    fireEvent.change(screen.getByLabelText("Group name"), { target: { value: "   " } });
    expect(submit).toBeDisabled();
    expect(calls).toHaveLength(0);
  });

  it("shows the offline anchor-tool instructions and the anchor tradeoff; no keygen and no private-key field", () => {
    const { fetchFn } = makeFetch({});
    renderPanel({ view: "create", status: localOnlyStatus(), fetchFn });
    const text = document.body.textContent ?? "";
    expect(text).toMatch(/offline anchor tool/);
    expect(text).toMatch(/anchor-keygen/);
    expect(text).toMatch(/keep the private key offline/i);
    expect(text).toMatch(/only takes the public key/);
    expect(text).toMatch(/Losing the anchor removes break-glass recovery/);
    expect(text).toMatch(/anchor compromise is root compromise/);
    expect(text).toMatch(/The page never generates, shows or stores/);
    expect(document.querySelector("[data-lf-create-admin-note], [data-lf-warning='create-admin-tradeoff']")).not.toBeNull();
    expect(text).toMatch(/removing or leaving that admin needs the offline recovery anchor/);
    const link = screen.getByRole("link", { name: /Offline anchor tool and runbook/ });
    expect(link.getAttribute("href")).toContain("docs/QUICKSTART.md");
    const inputs = Array.from(document.querySelectorAll("input, textarea"));
    for (const input of inputs) {
      const label = `${input.getAttribute("aria-label") ?? ""} ${input.getAttribute("name") ?? ""}`;
      expect(label).not.toMatch(/private|seed|generate/i);
    }
    expect(screen.queryByRole("button", { name: /generate|keygen|without anchor|skip/i })).toBeNull();
    expectNoHostCopy();
  });

  it("posts only {name, anchor_pubkey}, never calls an anchor-setup route, and stores or logs nothing", async () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const log = vi.spyOn(console, "log").mockImplementation(() => {});
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/create": () => reply(200, rawStatus({ role: "admin", admins: [DEV_A] }))
    });
    const harness = renderPanel({ view: "create", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Group name"), { target: { value: " Home " } });
    fireEvent.change(screen.getByLabelText("Recovery anchor public key"), { target: { value: ANCHOR_PUB.toUpperCase() } });
    fireEvent.click(screen.getByRole("button", { name: "Create group" }));
    await waitFor(() => expect(harness.onJoined).toHaveBeenCalledTimes(1));
    const creates = calls.filter((call) => call.url === "/api/group/create");
    expect(creates).toHaveLength(1);
    expect(creates[0].method).toBe("POST");
    expect(creates[0].body).toEqual({ name: "Home", anchor_pubkey: ANCHOR_PUB.toUpperCase() });
    expect(Object.keys(creates[0].body as object).sort()).toEqual(["anchor_pubkey", "name"]);
    expect(calls.some((call) => call.url.includes("/anchor/setup"))).toBe(false);
    const posted = JSON.stringify(calls.map((call) => call.body));
    expect(posted).not.toMatch(/private|seed|generate_anchor/i);
    expect(harness.onChanged).toHaveBeenCalled();
    expect(setItem).not.toHaveBeenCalled();
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
    expect(log).not.toHaveBeenCalled();
    expect(screen.getByText(/Group "Home" created\. This machine is the first admin\./)).toBeInTheDocument();
    expectNoHostCopy();
  });

  it("maps invalid_anchor and already_in_group to named refusals with the next step", async () => {
    const routes: Record<string, () => Response> = {
      "POST /api/group/create": () => failReply(400, "invalid_anchor")
    };
    const { fetchFn } = makeFetch(routes);
    renderPanel({ view: "create", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Group name"), { target: { value: "Home" } });
    fireEvent.change(screen.getByLabelText("Recovery anchor public key"), { target: { value: ANCHOR_PUB } });
    fireEvent.click(screen.getByRole("button", { name: "Create group" }));
    await waitFor(() => expect(hook("[data-lf-group-error='create-error']")).toHaveTextContent(/64-hex recovery anchor public key is required/));
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Open Group panel" })).toBeNull();
  });

  it("shows already_in_group with an Open Group panel action", async () => {
    const { fetchFn } = makeFetch({
      "POST /api/group/create": () => failReply(409, "already_in_group")
    });
    renderPanel({ view: "create", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Group name"), { target: { value: "Home" } });
    fireEvent.change(screen.getByLabelText("Recovery anchor public key"), { target: { value: ANCHOR_PUB } });
    fireEvent.click(screen.getByRole("button", { name: "Create group" }));
    await waitFor(() => expect(hook("[data-lf-group-error='create-error']")).toHaveTextContent(/already belongs to a group/));
    fireEvent.click(screen.getByRole("button", { name: "Open Group panel" }));
    expect(screen.getByRole("heading", { name: "This machine is not in a group" })).toBeInTheDocument();
  });

  it("offers Retry after a 503 storage_error and does not double-submit while pending", async () => {
    let release: (response: Response) => void = () => undefined;
    const pending = new Promise<Response>((resolve) => {
      release = resolve;
    });
    let attempts = 0;
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/create": () => {
        attempts += 1;
        return attempts === 1
          ? failReply(503, "storage_error")
          : pending;
      }
    });
    const harness = renderPanel({ view: "create", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Group name"), { target: { value: "Home" } });
    fireEvent.change(screen.getByLabelText("Recovery anchor public key"), { target: { value: ANCHOR_PUB } });
    fireEvent.click(screen.getByRole("button", { name: "Create group" }));
    await waitFor(() => expect(hook("[data-lf-group-error='create-error']")).toHaveTextContent(/could not be saved or read/));
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Creating group…" })).toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "Creating group…" }));
    expect(calls.filter((call) => call.url === "/api/group/create")).toHaveLength(2);
    await act(async () => {
      release(reply(200, rawStatus({})));
    });
    await waitFor(() => expect(harness.onJoined).toHaveBeenCalledTimes(1));
  });
});

describe("join a group (invite only)", () => {
  it("refuses a malformed paste, a 64-hex peer id and an IP:port locally without sending anything", () => {
    const { fetchFn, calls } = makeFetch({});
    renderPanel({ view: "join", status: localOnlyStatus(), fetchFn });
    const submit = screen.getByRole("button", { name: "Join group" });
    expect(submit).toBeDisabled();
    const input = screen.getByLabelText("Invite link or code");
    fireEvent.change(input, { target: { value: "nonsense paste" } });
    fireEvent.click(submit);
    expect(hook("[data-lf-group-error='join-error']")).toHaveTextContent(/does not look like an invite link or code/);
    fireEvent.change(input, { target: { value: ANCHOR_PUB } });
    fireEvent.click(submit);
    expect(hook("[data-lf-group-error='join-error']")).toHaveTextContent(/older peer id, not an invite/);
    fireEvent.change(input, { target: { value: "100.112.30.125:7737" } });
    fireEvent.click(submit);
    expect(hook("[data-lf-group-error='join-error']")).toHaveTextContent(/That is an address, not an invite/);
    expect(calls).toHaveLength(0);
    expectNoHostCopy();
  });

  it("posts {invite} for a link and {code} for a one-time code, never a host field", async () => {
    const routes: Record<string, () => Response> = {
      "POST /api/group/join": () => reply(200, rawStatus({ role: "member", admins: [DEV_B] }))
    };
    const { fetchFn, calls } = makeFetch(routes);
    const harness = renderPanel({ view: "join", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Invite link or code"), { target: { value: INVITE_URI } });
    fireEvent.click(screen.getByRole("button", { name: "Join group" }));
    await waitFor(() => expect(harness.onJoined).toHaveBeenCalledTimes(1));
    const uriCall = calls.find((call) => call.url === "/api/group/join");
    expect(uriCall?.body).toEqual({ invite: INVITE_URI });
    expect(JSON.stringify(uriCall?.body)).not.toMatch(/host_peer_id|host|peer_id/i);
    expect(harness.onChanged).toHaveBeenCalled();
    harness.unmount();

    calls.length = 0;
    const second = renderPanel({ view: "join", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Invite link or code"), { target: { value: INVITE_CODE } });
    fireEvent.click(screen.getByRole("button", { name: "Join group" }));
    await waitFor(() => expect(second.onJoined).toHaveBeenCalledTimes(1));
    const codeCall = calls.find((call) => call.url === "/api/group/join");
    expect(codeCall?.body).toEqual({ code: INVITE_CODE });
    expect(Object.keys(codeCall?.body as object)).toEqual(["code"]);
  });

  it.each([
    ["invite_not_synced", 503, /has not merged this invite yet — try the other peer or Retry/, 5000, true],
    ["join_unreachable", 503, /No bootstrap peer from the invite could be reached from this machine/, undefined, true],
    ["invite_expired", 409, /This invite has expired\. Ask an admin to create a new one\./, undefined, false],
    ["invite_already_used", 409, /This invite was already used\. Ask an admin to create a new one\./, undefined, false],
    ["invite_cleared", 409, /An admin change cleared the outstanding invite codes\. Ask an admin to reissue the invite\./, undefined, false],
    ["invite_binding_mismatch", 409, /This invite is bound to a different machine\. Ask an admin for an invite for this machine\./, undefined, false],
    ["group_mismatch", 409, /This invite belongs to a different group than the one this machine knows\./, undefined, false],
    ["verification_failed", 409, /The group's genesis or fence signatures did not verify\. Nothing was joined\./, undefined, false],
    ["rate_limited", 429, /Too many attempts\. Wait a moment and try again\. Retry in about 3 seconds\./, 3000, true],
    ["host_address_retired", 400, /That is not an invite\. Paste the invite link or code an admin sent you/, undefined, false]
  ])("names the join refusal %s with its next step", async (code, status, pattern, retryAfterMs, showsRetry) => {
    const { fetchFn } = makeFetch({
      "POST /api/group/join": () => failReply(status, code, "refused", retryAfterMs)
    });
    renderPanel({ view: "join", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Invite link or code"), { target: { value: INVITE_URI } });
    fireEvent.click(screen.getByRole("button", { name: "Join group" }));
    await waitFor(() => expect(hook("[data-lf-group-error='join-error']")).toHaveTextContent(pattern));
    const retry = screen.queryByRole("button", { name: "Retry" });
    if (showsRetry) expect(retry).not.toBeNull();
    else expect(retry).toBeNull();
    if (retryAfterMs !== undefined) expect(hook("[data-lf-group-error='join-error']")).toHaveTextContent(/Retry in about/);
    expectNoHostCopy();
  });

  it("retries invite_not_synced with a fresh request and honours the Retry-After message", async () => {
    let attempts = 0;
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/join": () => {
        attempts += 1;
        return attempts === 1
          ? failReply(503, "invite_not_synced", "not merged yet", 5000)
          : reply(200, rawStatus({ role: "member", admins: [DEV_B] }));
      }
    });
    const harness = renderPanel({ view: "join", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Invite link or code"), { target: { value: INVITE_URI } });
    fireEvent.click(screen.getByRole("button", { name: "Join group" }));
    await waitFor(() => expect(hook("[data-lf-group-error='join-error']")).toHaveTextContent(/try the other peer or Retry/));
    expect(hook("[data-lf-group-error='join-error']")).toHaveTextContent(/Retry in about 5 seconds/);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(harness.onJoined).toHaveBeenCalledTimes(1));
    expect(calls.filter((call) => call.url === "/api/group/join")).toHaveLength(2);
  });

  it("shows Joining… while in flight and never posts twice", async () => {
    let release: (response: Response) => void = () => undefined;
    const pending = new Promise<Response>((resolve) => {
      release = resolve;
    });
    const { fetchFn, calls } = makeFetch({ "POST /api/group/join": () => pending });
    const harness = renderPanel({ view: "join", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Invite link or code"), { target: { value: INVITE_URI } });
    fireEvent.click(screen.getByRole("button", { name: "Join group" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Joining…" })).toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "Joining…" }));
    expect(calls.filter((call) => call.url === "/api/group/join")).toHaveLength(1);
    await act(async () => {
      release(reply(200, rawStatus({ role: "member", admins: [DEV_B] })));
    });
    await waitFor(() => expect(harness.onJoined).toHaveBeenCalledTimes(1));
  });

  it("shows the awaiting-acceptance state without claiming joined, and lets Retry check again", async () => {
    let attempts = 0;
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/join": () => {
        attempts += 1;
        return attempts === 1
          ? reply(200, { joined: false, state: "pending_acceptance" })
          : reply(200, rawStatus({ role: "member", admins: [DEV_B] }));
      }
    });
    const harness = renderPanel({ view: "join", status: localOnlyStatus(), fetchFn });
    fireEvent.change(screen.getByLabelText("Invite link or code"), { target: { value: INVITE_URI } });
    fireEvent.click(screen.getByRole("button", { name: "Join group" }));
    await waitFor(() => expect(hook("[data-lf-join-pending]")).toHaveTextContent(/Waiting for the group to accept this machine/));
    expect(harness.onJoined).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Invite link or code")).toBeDisabled();
    fireEvent.click(within(hook("[data-lf-join-pending]")).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(harness.onJoined).toHaveBeenCalledTimes(1));
    expect(calls.filter((call) => call.url === "/api/group/join")).toHaveLength(2);
  });
});

describe("joined group facts (admin)", () => {
  it("renders hostless facts, anchors, endpoints, policy and admin actions; reads no Fleet/token lists", () => {
    const { fetchFn, calls } = makeFetch({});
    renderPanel({ view: "group", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    expect(screen.getByRole("dialog", { name: 'Group "Local"' })).toBeInTheDocument();
    expect(hook("[data-lf-group-id]")).toHaveTextContent(GROUP_ID);
    expect(hook("[data-lf-group-name]")).toHaveTextContent("Local");
    expect(hook("[data-lf-group-role]")).toHaveTextContent("Admin");
    expect(hook("[data-lf-group-admins]")).toHaveTextContent("workshop");
    expect(hook("[data-lf-group-members]")).toHaveTextContent("3 machines");
    expect(hook("[data-lf-anchor-state]")).toHaveAttribute("data-lf-anchor-state", "configured");
    expect(hook("[data-lf-anchor-fingerprint]")).toHaveTextContent(ANCHOR_FP);
    expect(hook("[data-lf-token-epoch]")).toHaveTextContent("2");
    expect(hook("[data-lf-sync-state]")).toHaveAttribute("data-lf-sync-state", "fresh");
    expect(hook("[data-lf-mcp-local]")).toHaveTextContent("http://127.0.0.1:7737/mcp");
    expect(hook("[data-lf-mcp-group]")).toHaveTextContent("http://127.0.0.1:7737/mcp/all");
    expect(hook("[data-lf-policy]")).toHaveTextContent("Member destructive tools");
    expect(hook("[data-lf-policy]")).toHaveTextContent("Allowed on the page");
    expect(hook("[data-lf-admin-warning]")).toHaveTextContent(/You are the only admin/);
    expect(hook("[data-lf-admin-warning]")).toHaveTextContent(/removing or leaving this admin needs the offline recovery anchor/);
    expect(hook("[data-lf-epoch-warning]")).toHaveTextContent(/Advancing the token epoch invalidates every existing fleet token and page grant — re-mint tokens/);
    expect(hook("[data-lf-member-list]").querySelectorAll("li")).toHaveLength(3);
    expect(hook("[data-lf-member-list]")).toHaveTextContent("this machine");
    for (const name of ["Invite a machine", "Promote member", "Remove machine", "Pending admin changes", "Recovery", "Rename group", "Leave group"]) {
      expect(screen.getByRole("button", { name: new RegExp(`^${name}`) })).toBeInTheDocument();
    }
    expect(screen.queryByRole("button", { name: "Pair this machine as admin" })).toBeNull();
    expect(document.body.textContent).toMatch(/remote machine tabs call \/api\/group\/mcp/);
    expect(document.body.textContent).toMatch(/reaches only the machines the token names/);
    expect(calls).toHaveLength(0);
    expectNoHostCopy();
  });

  it("renders MCP access with both doors, the direct page path, pilot honesty and no all-machines scope", () => {
    renderPanel({ view: "mcp", status: parsedStatus({}), fetchFn: makeFetch({}).fetchFn });
    expect(screen.getByRole("dialog", { name: "MCP access" })).toBeInTheDocument();
    expect(hook("[data-lf-mcp-local]")).toHaveTextContent("/mcp");
    expect(hook("[data-lf-mcp-group]")).toHaveTextContent("/mcp/all");
    expect(hook("[data-lf-mcp-page]")).toHaveTextContent("/api/group/mcp");
    expect(document.body.textContent).toMatch(/reaches only the machines the token names/);
    expect(document.body.textContent).toMatch(/page never uses it/);
    expect(hook("[data-lf-mcp-pilot]")).toHaveTextContent(/pilot on this candidate: the hostless group is the direction and is not deployed until cutover/);
    expect(hook("[data-lf-mcp-pilot]")).toHaveTextContent(/can be slow or unreachable while the canary is being validated/);
    expect(document.body.textContent).toMatch(/does not retry it forever/);
    expectNoHostCopy();
  });

  it.each([
    [[DEV_A, DEV_B], /Two admins: every admin change needs both signatures/],
    [[DEV_A, DEV_B, DEV_C], /Three admins: removing one needs the other two signatures/]
  ])("states the admin-set tradeoff for %i admins", (admins, pattern) => {
    const { fetchFn } = makeFetch({});
    renderPanel({ view: "group", status: parsedStatus({ admins }), fetchFn });
    expect(hook("[data-lf-admin-warning]")).toHaveTextContent(pattern);
  });

  it("shows the member gating: no admin actions, a pairing entry and 'An admin can do this'", () => {
    const { fetchFn } = makeFetch({});
    renderPanel({ view: "group", status: parsedStatus({ role: "member", admins: [DEV_B] }), fetchFn });
    expect(hook("[data-lf-group-role]")).toHaveTextContent("Member");
    expect(screen.getByRole("button", { name: /^Pending admin changes/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Pair this machine as admin" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Recovery" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Leave group" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Invite a machine" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Promote member" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Remove machine" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Rename group" })).toBeNull();
    expect(hook("[data-lf-gated-note]")).toHaveTextContent(/An admin can do this/);
    expectNoHostCopy();
  });

  it("redeems a pairing code without claiming admin; the role changes only after the status says so", async () => {
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/pair/redeem": () =>
        reply(200, { accepted: true, proposal_id: "prop-1", fence_id: FENCE_2, state: "pending_signatures", target_accepted: true, applied: false })
    });
    const harness = renderPanel({ view: "group", status: parsedStatus({ role: "member", admins: [DEV_B] }), fetchFn });
    fireEvent.click(screen.getByRole("button", { name: "Pair this machine as admin" }));
    expect(screen.getByRole("heading", { name: "Pair this machine as admin" })).toBeInTheDocument();
    expect(document.body.textContent).toMatch(/The code only finds the request; it does not grant admin/);
    fireEvent.change(screen.getByLabelText("Pairing code"), { target: { value: "ABCD-2345" } });
    fireEvent.click(screen.getByRole("button", { name: "Redeem pairing code" }));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/pair/redeem")?.body).toEqual({ code: "ABCD-2345" }));
    await waitFor(() => expect(hook("[data-lf-pair-redeemed]")).toHaveTextContent(/Code accepted — this machine's acceptance is recorded/));
    expect(hook("[data-lf-pair-redeemed]")).toHaveTextContent(/not an admin until the remaining admins sign/);
    expect(hook("[data-lf-pair-redeemed]")).toHaveAttribute("data-lf-pair-applied", "false");
    expect(harness.onChanged).toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "← Group panel" }));
    expect(hook("[data-lf-group-role]")).toHaveTextContent("Member");
  });

  it("names invalid_code on the pairing code redemption", async () => {
    const { fetchFn } = makeFetch({
      "POST /api/group/pair/redeem": () => failReply(404, "invalid_code")
    });
    renderPanel({ view: "pair", status: parsedStatus({ role: "member", admins: [DEV_B] }), fetchFn });
    fireEvent.change(screen.getByLabelText("Pairing code"), { target: { value: "WRONG" } });
    fireEvent.click(screen.getByRole("button", { name: "Redeem pairing code" }));
    await waitFor(() => expect(hook("[data-lf-group-error='pair-error']")).toHaveTextContent(/That pairing code is not valid or has expired/));
  });
});

describe("sync, out-of-sync and presence states", () => {
  it("shows the out-of-sync warning with the last merged time and runs an explicit bounded Sync now", async () => {
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/sync": () =>
        reply(200, {
          ok: true,
          sync: { state: "fresh", last_merged_fence: FENCE_2, last_synced_ms: NOW_MS, reachable_peers: 1, total_peers: 1, pending_proposals: 0, pending_ops: 0 },
          peers: [
            { id: DEV_B, name: "attic", reachable: true, error: null, ms: 12 },
            { id: DEV_C, name: "loft", reachable: false, error: "unreachable", ms: 1000 }
          ],
          observed_ms: NOW_MS
        })
    });
    const harness = renderPanel({
      view: "group",
      status: parsedStatus({ sync: { state: "stale", pendingOps: 2, lastSyncedMs: NOW_MS - 300_000 } }),
      fetchFn
    });
    expect(hook("[data-lf-warning='panel-out-of-sync']")).toHaveTextContent(/has not merged the latest group state/);
    expect(hook("[data-lf-warning='panel-out-of-sync']")).toHaveTextContent(/pending changes may need to be reissued/);
    expect(hook("[data-lf-sync-state]")).toHaveTextContent("Out of sync");
    fireEvent.click(hook("[data-lf-sync-now]"));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/sync")?.body).toEqual({ wait_ms: 1500 }));
    await waitFor(() => expect(hook("[data-lf-notice='group-notice']")).toHaveTextContent(/Sync finished: 1 of 1 peers reachable from this machine\. Unreachable: loft \(unreachable\)\./));
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("shows waiting_for_peers as still-a-member, and syncing as a bounded status note", () => {
    const first = renderPanel({
      view: "group",
      status: parsedStatus({ sync: { state: "waiting_for_peers", reachablePeers: 0, totalPeers: 2 } }),
      fetchFn: makeFetch({}).fetchFn
    });
    expect(hook("[data-lf-warning='panel-waiting-for-peers']")).toHaveTextContent(/still a member of the group; no peer is reachable/);
    first.unmount();
    renderPanel({
      view: "group",
      status: parsedStatus({ sync: { state: "syncing" } }),
      fetchFn: makeFetch({}).fetchFn
    });
    expect(hook("[data-lf-syncing]")).toHaveTextContent(/Syncing…/);
    expect(hook("[data-lf-sync-state]")).toHaveTextContent("Syncing…");
  });
});

describe("invite reissue, migration and legacy states", () => {
  it("warns on the group panel that an admin change cleared invites and opens the invite sheet", () => {
    const { fetchFn } = makeFetch({});
    renderPanel({
      view: "group",
      status: parsedStatus({ inviteReissueRequired: true, invites: { live: 0, clearedAtMs: NOW_MS - 1000, clearedByFenceId: FENCE_2, clearedReason: "admin_add" } }),
      fetchFn
    });
    expect(hook("[data-lf-warning='panel-invite-reissue']")).toHaveTextContent("An admin change cleared the outstanding invite codes. Reissue them.");
    fireEvent.click(screen.getByRole("button", { name: "Open invites" }));
    expect(screen.getByRole("heading", { name: "Invite a machine" })).toBeInTheDocument();
  });

  it("shows the migration/pilot note with explicit scopes and retired device tokens", () => {
    const { fetchFn } = makeFetch({});
    renderPanel({
      view: "group",
      status: parsedStatus({
        migration: { migrated: true, from: "2.2.0-host", epoch: 2, bundle_hash: "9".repeat(64), migrated_ms: NOW_MS, pilot: true }
      }),
      fetchFn
    });
    const note = hook("[data-lf-warning='panel-migration']");
    expect(note).toHaveTextContent(/Pilot group · Migrated from 2\.2\.0-host/);
    expect(note).toHaveTextContent(/epoch 2/);
    expect(note).toHaveTextContent(/bundle 999999999999/);
    expect(note).toHaveTextContent(/device tokens were retired and must be re-minted as fleet tokens or replaced by local \/mcp/);
    expect(note).toHaveTextContent(/The old host authority is not consulted/);
    expectNoHostCopy();
  });

  it("shows legacy 2.2.0 config as migration-pending with no quiet dial and no unreachable state", () => {
    const { fetchFn, calls } = makeFetch({});
    renderPanel({
      view: "group",
      status: localOnlyStatus({ legacy: { host_config_present: true, host_authority: "retired" } }),
      fetchFn
    });
    const notice = hook("[data-lf-warning='legacy-migration-pending']");
    expect(notice).toHaveTextContent(/2\.2\.0 host group/);
    expect(notice).toHaveTextContent(/old host authority is retired or being migrated/);
    expect(notice).toHaveTextContent(/once migration completes/);
    expect(notice).toHaveTextContent(/makes no connection to the old group/);
    expect(document.body.textContent).not.toMatch(/unreachable/i);
    expect(calls).toHaveLength(0);
    expect(screen.getByRole("button", { name: "Join a group" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create a group" })).toBeInTheDocument();
    expectNoHostCopy();
  });
});

describe("removed, left, checking and read-failed states", () => {
  it("shows the removed notice with local data kept and offers Join, Create and Recovery", () => {
    const { fetchFn, calls } = makeFetch({});
    renderPanel({ view: "group", status: removedStatus(), fetchFn });
    const notice = hook("[data-lf-removed-notice]");
    expect(notice).toHaveTextContent(/This machine was removed from group Local/);
    expect(notice).toHaveTextContent(/Local data is kept\. Re-joining needs a fresh invite from an admin\./);
    const removed = new Date(NOW_MS - 60_000);
    const pad = (value: number): string => String(value).padStart(2, "0");
    const removedAt = `${removed.getFullYear()}-${pad(removed.getMonth() + 1)}-${pad(removed.getDate())} ${pad(removed.getHours())}:${pad(removed.getMinutes())}`;
    expect(notice).toHaveTextContent(`at ${removedAt}`);
    expect(screen.getByRole("button", { name: "Join a group" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create a group" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Import signed recovery change" })).toBeInTheDocument();
    expect(document.querySelector("[data-lf-group-id]")).toBeNull();
    expect(document.querySelector("[data-lf-member-list]")).toBeNull();
    expect(calls).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "Join a group" }));
    expect(screen.getByRole("heading", { name: "Join a group" })).toBeInTheDocument();
    expectNoHostCopy();
  });

  it("lets a removed machine run a bounded Sync now to discover the current state", async () => {
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/sync": () =>
        reply(200, { ok: true, sync: { state: "fresh", reachable_peers: 0, total_peers: 0 }, peers: [], observed_ms: NOW_MS })
    });
    renderPanel({ view: "group", status: removedStatus(), fetchFn });
    fireEvent.click(hook("[data-lf-sync-now]"));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/sync")?.body).toEqual({ wait_ms: 1500 }));
    await waitFor(() => expect(hook("[data-lf-notice='group-notice']")).toHaveTextContent(/Sync finished: 0 of 0 peers reachable/));
  });

  it("shows the left notice and keeps local data", () => {
    const { fetchFn } = makeFetch({});
    renderPanel({ view: "group", status: leftStatus(), fetchFn });
    expect(hook("[data-lf-left-notice]")).toHaveTextContent(/Left group Local\. Local data is kept\./);
    expect(screen.getByRole("button", { name: "Join a group" })).toBeInTheDocument();
    expectNoHostCopy();
  });

  it("shows a bounded reading state before the first status and a retryable read failure after it", () => {
    const { fetchFn } = makeFetch({});
    const first = renderPanel({ view: "group", status: null, fetchFn });
    expect(screen.getByRole("status")).toHaveTextContent(/Reading this machine/);
    first.unmount();
    const second = renderPanel({ view: "group", status: null, fetchFn, readFailed: true, readReason: "timed out" });
    expect(hook("[data-lf-group-error='status-error']")).toHaveTextContent(/Could not read this machine's group state: timed out/);
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(second.onRetryStatus).toHaveBeenCalledTimes(1);
  });
});

describe("promote a member", () => {
  it("picks a member from the current list, proposes the promotion and never claims it applied", async () => {
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/promote": () =>
        reply(200, {
          proposal: {
            proposal_id: "prop-add",
            kind: "admin_add",
            fence_id: FENCE_2,
            generation: 5,
            base_fence_id: FENCE_2,
            summary: "Promote attic to admin",
            target_device_id: DEV_B,
            target_name: "attic",
            proposed_by: DEV_A,
            created_ms: NOW_MS,
            expires_ms: EXPIRES_MS,
            state: "pending_acceptance",
            required_signers: [DEV_A, DEV_B],
            collected_signers: [DEV_A],
            missing_signers: [DEV_B],
            target_accepted: false,
            needs_my_signature: false,
            needs_my_acceptance: false,
            signable: false,
            blocked_reason: null
          },
          pairing_code: null
        })
    });
    const harness = renderPanel({ view: "group", status: parsedStatus({ admins: [DEV_A], members: undefined }), fetchFn });
    fireEvent.click(screen.getByRole("button", { name: "Promote member" }));
    expect(screen.getByRole("heading", { name: "Promote a member to admin" })).toBeInTheDocument();
    expect(document.querySelector("[data-lf-promote-form] input")).toBeNull();
    const submit = hook("[data-lf-promote-submit]");
    expect(submit).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Member to promote"), { target: { value: DEV_B } });
    expect(submit).toBeEnabled();
    fireEvent.click(submit);
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/promote")?.body).toEqual({ device_id: DEV_B }));
    await waitFor(() => expect(hook("[data-lf-promote-result]")).toHaveTextContent(/Promotion proposed for attic\./));
    expect(hook("[data-lf-promote-result]")).toHaveAttribute("data-lf-promote-applied", "false");
    expect(hook("[data-lf-promote-result]")).toHaveTextContent(/Waiting for attic to accept on their machine/);
    expect(hook("[data-lf-promote-result]")).toHaveTextContent(/Missing signatures: attic/);
    expect(document.body.textContent).not.toMatch(/Promotion of attic was applied/);
    expect(harness.onChanged).toHaveBeenCalled();
    expectNoHostCopy();
  });

  it("issues a pairing code that only finds the request, with copy and expiry", async () => {
    const clipboard = stubClipboard();
    try {
      const { fetchFn, calls } = makeFetch({
        "POST /api/group/pair": () =>
          reply(200, {
            proposal: {
              proposal_id: "prop-add",
              kind: "admin_add",
              summary: "Promote attic to admin",
              target_device_id: DEV_B,
              target_name: "attic",
              proposed_by: DEV_A,
              expires_ms: EXPIRES_MS,
              state: "pending_acceptance",
              required_signers: [DEV_A],
              collected_signers: [DEV_A],
              missing_signers: [],
              target_accepted: false
            },
            pairing_code: "ABCD-2345",
            pairing_expires_at_ms: EXPIRES_MS
          })
      });
      renderPanel({ view: "promote", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
      fireEvent.change(screen.getByLabelText("Member to promote"), { target: { value: DEV_B } });
      fireEvent.click(hook("[data-lf-promote-pair-submit]"));
      await waitFor(() => expect(calls.find((call) => call.url === "/api/group/pair")?.body).toEqual({ device_id: DEV_B }));
      await waitFor(() => expect(hook("[data-lf-pair-code-value]")).toHaveTextContent("ABCD-2345"));
      expect(document.body.textContent).toMatch(/The code only finds the request; it does not grant admin/);
      expect(document.body.textContent).toMatch(/Waiting for the target to accept/);
      fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
      await waitFor(() => expect(clipboard.written).toEqual(["ABCD-2345"]));
      expect(screen.getByRole("button", { name: "Copied" })).toBeInTheDocument();
    } finally {
      clipboard.restore();
    }
  });

  it("maps admin_change_in_progress to a named refusal with the pending-changes next step", async () => {
    const { fetchFn } = makeFetch({
      "POST /api/group/promote": () => failReply(409, "admin_change_in_progress")
    });
    renderPanel({ view: "promote", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    fireEvent.change(screen.getByLabelText("Member to promote"), { target: { value: DEV_B } });
    fireEvent.click(hook("[data-lf-promote-submit]"));
    await waitFor(() => expect(hook("[data-lf-group-error='promote-error']")).toHaveTextContent(/Another admin change is pending/));
    fireEvent.click(screen.getByRole("button", { name: "Review pending admin changes" }));
    expect(screen.getByRole("heading", { name: "Pending admin changes" })).toBeInTheDocument();
  });
});

describe("remove a machine", () => {
  it("removes a non-admin member, reports revoked tokens and the pending-sync wording", async () => {
    const { fetchFn, calls } = makeFetch({
      [`POST /api/group/machines/${DEV_B}/remove`]: () =>
        reply(200, { removed: DEV_B, kind: "member", state: "applied", pending_sync: true, token_revocations: ["tok-1", "tok-2"] })
    });
    const harness = renderPanel({ view: "remove", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    expect(document.querySelector("[data-lf-remove-form] input")).toBeNull();
    expect(hook("[data-lf-remove-submit]")).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Machine to remove"), { target: { value: DEV_B } });
    expect(hook("[data-lf-warning='remove-member-warning']")).toHaveTextContent(/tombstones the fleet tokens scoped to this machine/);
    fireEvent.click(hook("[data-lf-remove-submit]"));
    await waitFor(() => expect(calls.find((call) => call.url === `/api/group/machines/${DEV_B}/remove`)?.method).toBe("POST"));
    await waitFor(() => expect(hook("[data-lf-remove-result]")).toHaveTextContent(/Removed attic\./));
    expect(hook("[data-lf-remove-result]")).toHaveTextContent(/2 fleet tokens revoked\. attic keeps its local data and needs a fresh invite to re-join\./);
    expect(hook("[data-lf-remove-result]")).toHaveAttribute("data-lf-remove-applied", "true");
    expect(hook("[data-lf-remove-pending-sync]")).toHaveTextContent(/Removal applied here; other machines enforce it as they sync/);
    expect(harness.onChanged).toHaveBeenCalled();
    expectNoHostCopy();
  });

  it("treats removing an admin as a pending proposal (3 admins), waiting for another admin and warning about the epoch", async () => {
    const { fetchFn, calls } = makeFetch({
      [`POST /api/group/machines/${DEV_B}/remove`]: () =>
        reply(200, {
          removed: DEV_B,
          kind: "admin",
          state: "pending_signatures",
          token_revocations: [],
          proposal: {
            proposal_id: "prop-rm",
            kind: "admin_remove",
            summary: "Remove attic from admins",
            target_device_id: DEV_B,
            target_name: "attic",
            proposed_by: DEV_A,
            state: "pending_signatures",
            required_signers: [DEV_A, DEV_C],
            collected_signers: [DEV_A],
            missing_signers: [DEV_C],
            target_accepted: false
          }
        })
    });
    renderPanel({ view: "remove", status: parsedStatus({ admins: [DEV_A, DEV_B, DEV_C] }), fetchFn });
    fireEvent.change(screen.getByLabelText("Machine to remove"), { target: { value: DEV_B } });
    expect(hook("[data-lf-warning='remove-admin-warning']")).toHaveTextContent(/advances the token epoch when applied: existing fleet tokens stop working and must be re-minted/);
    fireEvent.click(hook("[data-lf-remove-submit]"));
    await waitFor(() => expect(hook("[data-lf-remove-result]")).toHaveTextContent(/Removal of attic is a pending admin change/));
    expect(hook("[data-lf-remove-result]")).toHaveAttribute("data-lf-remove-applied", "false");
    expect(hook("[data-lf-remove-result]")).toHaveTextContent(/Waiting for another admin: loft/);
    expect(hook("[data-lf-remove-result]")).toHaveTextContent(/token epoch advances and existing fleet tokens must be re-minted/);
    expect(hook("[data-lf-remove-result]").textContent).not.toMatch(/Removed attic\./);
    expect(calls.find((call) => call.url === `/api/group/machines/${DEV_B}/remove`)?.body).toEqual({});
  });

  it("names anchor_recovery_required for a 1-2 admin removal and offers the Recovery path", async () => {
    const { fetchFn, calls } = makeFetch({
      [`POST /api/group/machines/${DEV_B}/remove`]: () => failReply(409, "anchor_recovery_required"),
      "GET /api/group/recovery": () => reply(200, { needed: false, reason: null, anchor: { configured: true, pubkey: ANCHOR_PUB, fingerprint: ANCHOR_FP }, head: null, conflict: null, pending: null, last_recovery: null })
    });
    renderPanel({ view: "remove", status: parsedStatus({ admins: [DEV_A, DEV_B] }), fetchFn });
    fireEvent.change(screen.getByLabelText("Machine to remove"), { target: { value: DEV_B } });
    expect(hook("[data-lf-warning='remove-admin-warning']")).toHaveTextContent(/needs the offline recovery anchor/);
    expect(hook("[data-lf-warning='remove-admin-warning']")).toHaveTextContent(/anchor_recovery_required/);
    fireEvent.click(hook("[data-lf-remove-submit]"));
    await waitFor(() => expect(hook("[data-lf-group-error='remove-error']")).toHaveTextContent(/Removing an admin in a group with one or two admins needs the offline recovery anchor/));
    expect(document.querySelector("[data-lf-remove-result]")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Open Recovery" }));
    await waitFor(() => expect(hook("[data-lf-recovery]")).toBeInTheDocument());
    expect(calls.some((call) => call.url === "/api/group/recovery")).toBe(true);
  });

  it("maps cannot_remove_self to the Leave path", async () => {
    const { fetchFn } = makeFetch({
      [`POST /api/group/machines/${DEV_B}/remove`]: () => failReply(409, "cannot_remove_self")
    });
    renderPanel({ view: "remove", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    fireEvent.change(screen.getByLabelText("Machine to remove"), { target: { value: DEV_B } });
    fireEvent.click(hook("[data-lf-remove-submit]"));
    await waitFor(() => expect(hook("[data-lf-group-error='remove-error']")).toHaveTextContent(/Use Leave group to remove this machine/));
    const actions = within(hook("[data-lf-group-error='remove-error']")).getAllByRole("button");
    fireEvent.click(actions.find((button) => button.textContent === "Leave group") as HTMLElement);
    expect(screen.getByRole("heading", { name: /Leave group/ })).toBeInTheDocument();
  });
});

describe("rename and leave", () => {
  it("renames the group as admin and posts only the new name", async () => {
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/rename": () => reply(200, { ok: true, name: "Home", state: "applied", pending_sync: true })
    });
    const harness = renderPanel({ view: "group", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    fireEvent.click(screen.getByRole("button", { name: "Rename group" }));
    expect(screen.getByLabelText("New group name")).toHaveValue("Local");
    fireEvent.change(screen.getByLabelText("New group name"), { target: { value: " Home " } });
    fireEvent.click(screen.getByRole("button", { name: "Save group name" }));
    await waitFor(() => expect(calls.find((call) => call.url === "/api/group/rename")?.body).toEqual({ name: "Home" }));
    await waitFor(() => expect(hook("[data-lf-notice='rename-notice']")).toHaveTextContent('Group renamed to "Home".'));
    expect(harness.onChanged).toHaveBeenCalled();
  });

  it("gates rename for members", () => {
    const { fetchFn } = makeFetch({});
    renderPanel({ view: "rename", status: parsedStatus({ role: "member", admins: [DEV_B] }), fetchFn });
    expect(hook("[data-lf-gated-note]")).toHaveTextContent(/Only a group admin can rename the group/);
    expect(document.querySelector("[data-lf-rename-submit]")).toBeNull();
  });

  it("leaves as a member: local data kept, onChanged then onLeft called", async () => {
    const { fetchFn, calls } = makeFetch({
      "POST /api/group/leave": () => reply(200, { left: true, kind: "member", state: "applied", pending_sync: true, group: { id: GROUP_ID, name: "Local" } })
    });
    const harness = renderPanel({ view: "leave", status: parsedStatus({ role: "member", admins: [DEV_B] }), fetchFn });
    expect(screen.getByRole("heading", { name: /Leave group/ })).toBeInTheDocument();
    expect(document.body.textContent).toMatch(/local data, sessions and files stay here/);
    fireEvent.click(screen.getByRole("button", { name: "Confirm leave" }));
    await waitFor(() => expect(harness.onLeft).toHaveBeenCalledTimes(1));
    expect(harness.onChanged).toHaveBeenCalled();
    expect(calls.find((call) => call.url === "/api/group/leave")?.body).toEqual({});
    expect(hook("[data-lf-notice='leave-notice']")).toHaveTextContent(/Left group Local\. Local data is kept\./);
  });

  it("treats an admin leave as a pending admin change and stays joined until the fence applies", async () => {
    const { fetchFn } = makeFetch({
      "POST /api/group/leave": () =>
        reply(200, {
          left: false,
          kind: "admin",
          state: "pending_signatures",
          proposal: {
            proposal_id: "prop-leave",
            kind: "admin_leave",
            summary: "Leave admin role",
            target_device_id: DEV_A,
            target_name: "workshop",
            proposed_by: DEV_A,
            state: "pending_signatures",
            required_signers: [DEV_A, DEV_B],
            collected_signers: [DEV_A],
            missing_signers: [DEV_B],
            target_accepted: false
          }
        })
    });
    const harness = renderPanel({ view: "leave", status: parsedStatus({ admins: [DEV_A, DEV_B] }), fetchFn });
    expect(document.body.textContent).toMatch(/leaving is an admin change the other admins must sign/);
    fireEvent.click(screen.getByRole("button", { name: "Confirm leave" }));
    await waitFor(() => expect(hook("[data-lf-notice='leave-notice']")).toHaveTextContent(/Leave is pending co-signatures; this machine remains in the group until the fence is applied\. Waiting for another admin: attic\./));
    expect(harness.onLeft).not.toHaveBeenCalled();
    expect(hook("[data-lf-leave-pending]")).toHaveTextContent(/This machine remains in the group until the fence is applied/);
  });

  it("names sole_admin_anchor_required for the sole admin and offers the Recovery path", async () => {
    const { fetchFn } = makeFetch({
      "POST /api/group/leave": () => failReply(409, "sole_admin_anchor_required"),
      "GET /api/group/recovery": () => reply(200, { needed: false, reason: null, anchor: { configured: true, pubkey: ANCHOR_PUB, fingerprint: ANCHOR_FP }, head: null, conflict: null, pending: null, last_recovery: null })
    });
    const harness = renderPanel({ view: "leave", status: parsedStatus({ admins: [DEV_A] }), fetchFn });
    expect(hook("[data-lf-warning='sole-admin-warning']")).toHaveTextContent(/You are the only admin/);
    expect(hook("[data-lf-warning='sole-admin-warning']")).toHaveTextContent(/sole_admin_anchor_required/);
    fireEvent.click(screen.getByRole("button", { name: "Confirm leave" }));
    await waitFor(() => expect(hook("[data-lf-group-error='leave-error']")).toHaveTextContent(/You are the only admin\. Promote another admin first, or use anchor recovery to leave\./));
    expect(harness.onLeft).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Open Recovery" }));
    await waitFor(() => expect(hook("[data-lf-recovery]")).toBeInTheDocument());
  });

  it("does not claim the leave is global while other machines still need to sync", async () => {
    const { fetchFn } = makeFetch({
      "POST /api/group/leave": () => reply(200, { left: true, kind: "member", state: "applied", pending_sync: true })
    });
    const harness = renderPanel({ view: "leave", status: parsedStatus({ role: "member", admins: [DEV_B] }), fetchFn });
    fireEvent.click(screen.getByRole("button", { name: "Confirm leave" }));
    await waitFor(() => expect(harness.onLeft).toHaveBeenCalled());
    expect(hook("[data-lf-notice='leave-notice']")).toHaveTextContent(/Left group Local\. Local data is kept\./);
    expect(document.body.textContent).not.toMatch(/left the group globally/i);
  });
});
