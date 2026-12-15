// The Access page's workspace section: the profile in force is the server's answer, a policy
// switch is confirmed before it writes, and every refusal keeps the server's own code on screen.
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { WorkspaceAdmin } from "./WorkspaceAdmin";
import { HttpError, type Device, type WorkspaceView } from "./api";
import { shortId } from "./format";

const mocks = vi.hoisted(() => ({
  workspace: vi.fn(),
  setWorkspacePolicy: vi.fn(),
  grantWorkspaceDevice: vi.fn(),
  revokeWorkspaceDevice: vi.fn()
}));

vi.mock("./api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./api")>();
  return {
    ...actual,
    api: { ...actual.api, ...mocks }
  };
});

const DEVICE_A = "a".repeat(64);
const DEVICE_B = "b".repeat(64);
const DEVICE_C = "c".repeat(64);
const DEVICE_D = "d".repeat(64);
const SHORT_B = shortId(DEVICE_B);
const SHORT_C = shortId(DEVICE_C);
const SHORT_D = shortId(DEVICE_D);
// The row button is named for the fleet's machine when it knows the id, else for the short id.
const REVOKE_WORKSHOP = "Revoke grant for workshop";

const view: WorkspaceView = {
  id: DEVICE_A,
  name: "Acme workspace",
  policy: "open",
  principals: 3,
  granted: [DEVICE_B]
};

const machine: Device = {
  id: DEVICE_B,
  name: "workshop",
  online: true,
  version: "0.3.42",
  last_seen_ms: Date.now()
};

beforeEach(() => {
  mocks.workspace.mockReset();
  mocks.setWorkspacePolicy.mockReset();
  mocks.grantWorkspaceDevice.mockReset();
  mocks.revokeWorkspaceDevice.mockReset();
  mocks.workspace.mockResolvedValue(view);
});

describe("WorkspaceAdmin", () => {
  it("shows the policy in force, the people count and the allowed machines", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    expect(await screen.findByText("3 people")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "Strict" })).toHaveAttribute("aria-pressed", "false");
    // The granted row names the fleet's machine when the id is one the fleet read knows.
    expect(screen.getByText("workshop")).toBeInTheDocument();
  });

  it("says it is reading before the workspace answer arrives", async () => {
    let resolveRead!: (answer: WorkspaceView) => void;
    mocks.workspace.mockReturnValue(new Promise<WorkspaceView>((resolve) => { resolveRead = resolve; }));
    render(<WorkspaceAdmin />);
    expect(screen.getByRole("status")).toHaveTextContent("Reading the workspace policy…");
    await act(async () => resolveRead(view));
    expect(await screen.findByText("3 people")).toBeInTheDocument();
  });

  it("draws an empty allow list as a sentence, not a blank", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [] });
    render(<WorkspaceAdmin />);
    expect(await screen.findByText(/No machines allowed/)).toBeInTheDocument();
  });

  it("expands the grant form from the empty grant list's action", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [] });
    render(<WorkspaceAdmin />);
    expect(await screen.findByText(/No machines allowed yet/)).toBeInTheDocument();
    // While nothing is granted the form is a disclosure: the empty state is the call to action.
    expect(screen.queryByLabelText("Allow a machine")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Allow a machine" }));
    expect(await screen.findByLabelText("Allow a machine")).toBeInTheDocument();
  });

  it("opens the grant form when the page's primary action asks for it", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [] });
    const { rerender } = render(<WorkspaceAdmin grantAsk={0} />);
    expect(await screen.findByText(/No machines allowed yet/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Allow a machine")).not.toBeInTheDocument();
    rerender(<WorkspaceAdmin grantAsk={1} />);
    expect(await screen.findByLabelText("Allow a machine")).toBeInTheDocument();
  });

  it("reports the policy in force to the page's status slot", async () => {
    const onPolicy = vi.fn();
    render(<WorkspaceAdmin onPolicy={onPolicy} />);
    expect(await screen.findByText("3 people")).toBeInTheDocument();
    // The report is an effect over the read's answer, so it lands after the DOM that proves the read.
    await waitFor(() => expect(onPolicy).toHaveBeenCalledWith("open"));
  });

  it("surfaces a refused read with the server's code and retries it", async () => {
    mocks.workspace.mockRejectedValueOnce(
      new HttpError(403, "workspace_policy_denied", "Only an admin of this workspace may read it.")
    );
    render(<WorkspaceAdmin />);
    expect(await screen.findByText(/workspace_policy_denied/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("3 people")).toBeInTheDocument();
  });

  it("asks for confirmation before it switches the policy", async () => {
    const strict = { ...view, policy: "strict" as const };
    mocks.setWorkspacePolicy.mockResolvedValue(strict);
    render(<WorkspaceAdmin />);
    fireEvent.click(await screen.findByRole("button", { name: "Strict" }));
    expect(mocks.setWorkspacePolicy).not.toHaveBeenCalled();
    expect(screen.getByText(/Switch to Strict\?/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Confirm switch" }));
    await waitFor(() => expect(mocks.setWorkspacePolicy).toHaveBeenCalledWith("strict"));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Strict" })).toHaveAttribute("aria-pressed", "true")
    );
  });

  it("writes nothing when the confirmation is cancelled", async () => {
    render(<WorkspaceAdmin />);
    fireEvent.click(await screen.findByRole("button", { name: "Strict" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByText(/Switch to Strict\?/)).not.toBeInTheDocument();
    expect(mocks.setWorkspacePolicy).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("aria-pressed", "true");
  });

  it("surfaces a refused policy switch with the server's code in the title", async () => {
    mocks.setWorkspacePolicy.mockRejectedValue(
      new HttpError(403, "workspace_policy_denied", "Only an admin of this workspace may change it.")
    );
    render(<WorkspaceAdmin />);
    fireEvent.click(await screen.findByRole("button", { name: "Strict" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm switch" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveAttribute("title", "workspace_policy_denied");
    expect(alert).toHaveTextContent(/Try again, or ask an owner for access/);
    // The refusal changed nothing: the view still reports the profile in force.
    expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("aria-pressed", "true");
  });

  it("allows a machine through the route and shows the answer's allow list", async () => {
    const granted = "c".repeat(64);
    mocks.grantWorkspaceDevice.mockResolvedValue({ ...view, granted: [...view.granted, granted] });
    render(<WorkspaceAdmin />);
    const input = await screen.findByLabelText("Allow a machine");
    // The id is canonicalised before it is sent: the server's canonical form is lowercase.
    fireEvent.change(input, { target: { value: granted.toUpperCase() } });
    fireEvent.click(screen.getByRole("button", { name: "Allow" }));
    await waitFor(() => expect(mocks.grantWorkspaceDevice).toHaveBeenCalledWith(granted));
    expect(await screen.findByText(new RegExp(`Allowed ${granted.slice(0, 10)}`))).toBeInTheDocument();
    expect(input).toHaveValue("");
  });

  it("surfaces a refused allow with the server's code in the title", async () => {
    mocks.grantWorkspaceDevice.mockRejectedValue(
      new HttpError(404, "workspace_device_denied", "No such device in this workspace.")
    );
    render(<WorkspaceAdmin />);
    fireEvent.change(await screen.findByLabelText("Allow a machine"), {
      target: { value: "d".repeat(64) }
    });
    fireEvent.click(screen.getByRole("button", { name: "Allow" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveAttribute("title", "workspace_device_denied");
  });

  it("bounds the allow input to the id's length and refuses a short id", async () => {
    render(<WorkspaceAdmin />);
    const input = await screen.findByLabelText("Allow a machine");
    expect(input).toHaveAttribute("maxlength", "64");
    const submit = screen.getByRole("button", { name: "Allow" });
    expect(submit).toBeDisabled();
    fireEvent.change(input, { target: { value: "a".repeat(63) } });
    expect(submit).toBeDisabled();
    fireEvent.change(input, { target: { value: "a".repeat(64) } });
    expect(submit).toBeEnabled();
    expect(screen.getByText(/64 hexadecimal characters \(64\/64\)/)).toBeInTheDocument();
  });

  // ---- Grant revoke: one row at a time, confirmed in the row, never the accent. ----

  it("draws one Revoke button per granted row, named for the row", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [DEVICE_B, DEVICE_C] });
    render(<WorkspaceAdmin devices={[machine]} />);
    expect(await screen.findByText("3 people")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: /^Revoke grant for / })).toHaveLength(2);
    expect(screen.getByRole("button", { name: REVOKE_WORKSHOP })).toBeInTheDocument();
    // The orphan row (the fleet read does not know DEVICE_C) still gets its own button, named by
    // the short id the row is drawn with: the route does not consult the registry, and cleaning up
    // a leftover row is what this control is for.
    expect(screen.getByRole("button", { name: `Revoke grant for ${SHORT_C}` })).toBeInTheDocument();
  });

  it("asks in the row before revoking, and states the Strict consequence", async () => {
    mocks.workspace.mockResolvedValue({ ...view, policy: "strict" });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    expect(mocks.revokeWorkspaceDevice).not.toHaveBeenCalled();
    expect(
      screen.getByText(
        "Revoke this device's grant? Under Strict, workshop is refused on its next request. A grant already issued stays valid until it expires; granting the device again restores access."
      )
    ).toBeInTheDocument();
  });

  it("asks in the row before revoking, and says an Open revoke only removes the row", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    expect(mocks.revokeWorkspaceDevice).not.toHaveBeenCalled();
    expect(
      screen.getByText(
        "Revoke this device's grant? Under Open every enrolled device is reachable anyway, so this only removes the row. Granting the device again restores the record."
      )
    ).toBeInTheDocument();
  });

  it("cancels the row question without writing and leaves the row intact", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByText(/Revoke this device's grant\?/)).not.toBeInTheDocument();
    expect(mocks.revokeWorkspaceDevice).not.toHaveBeenCalled();
    expect(screen.getByText(SHORT_B)).toBeInTheDocument();
    expect(screen.getByText("Allowed")).toBeInTheDocument();
  });

  it("revokes exactly the armed row's canonical id", async () => {
    mocks.revokeWorkspaceDevice.mockResolvedValue({ ...view, granted: [] });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    await waitFor(() => expect(mocks.revokeWorkspaceDevice).toHaveBeenCalledTimes(1));
    expect(mocks.revokeWorkspaceDevice).toHaveBeenCalledWith(DEVICE_B);
  });

  it("replaces the view with the server's answer and reports the revoked row", async () => {
    let resolveRevoke!: (answer: WorkspaceView) => void;
    mocks.revokeWorkspaceDevice.mockReturnValue(
      new Promise<WorkspaceView>((resolve) => {
        resolveRevoke = resolve;
      })
    );
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    // Nothing claims success before the server has answered.
    expect(screen.queryByText(/^Revoked /)).not.toBeInTheDocument();
    expect(screen.getByText(SHORT_B)).toBeInTheDocument();
    await act(async () =>
      resolveRevoke({ ...view, name: "Renamed by the server", principals: 9, granted: [] })
    );
    expect(await screen.findByText(`Revoked ${SHORT_B}.`)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: REVOKE_WORKSHOP })).not.toBeInTheDocument();
    expect(screen.queryByText(/Revoke this device's grant\?/)).not.toBeInTheDocument();
    expect(screen.getByText(/No machines allowed yet/)).toBeInTheDocument();
    // The page adopts the WHOLE answer: a local filter of the old view would keep its name and
    // principal count, so these two assertions are what optimistic deletion fails.
    expect(screen.getByText("Renamed by the server")).toBeInTheDocument();
    expect(screen.getByText("9 people")).toBeInTheDocument();
    // The write's answer is the truth; the page does not re-read the workspace.
    expect(mocks.workspace).toHaveBeenCalledTimes(1);
  });

  it("keeps the grant form plain and marks the revoke confirmation danger, not accent", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    // Access's one accent is the heading's Connect a client, outside this panel (page-anatomy A3):
    // the panel itself draws no .primary, the armed row adds no second accent.
    expect(document.querySelectorAll(".primary")).toHaveLength(0);
    expect(screen.getByRole("button", { name: "Allow" })).not.toHaveClass("primary");
    const confirm = screen.getByRole("button", { name: "Revoke grant" });
    expect(confirm).toHaveClass("danger");
    expect(confirm).not.toHaveClass("primary");
    const trigger = screen.getByRole("button", { name: REVOKE_WORKSHOP });
    expect(trigger).not.toHaveClass("primary");
    expect(trigger).not.toHaveClass("danger");
  });

  it("keeps the row armed and shows the server's code when the revoke is refused", async () => {
    mocks.revokeWorkspaceDevice.mockRejectedValue(
      new HttpError(403, "workspace_policy_denied", "Only an admin of this workspace may change it.")
    );
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveAttribute("title", "workspace_policy_denied");
    expect(alert).toHaveTextContent(/Could not revoke the device grant\. Try again, or ask an owner for access/);
    expect(alert).toHaveTextContent("Only an admin of this workspace may change it.");
    // The question stays armed, the row and the read view are untouched, so retry is one click.
    expect(screen.getByText(/Revoke this device's grant\?/)).toBeInTheDocument();
    expect(screen.getByText(SHORT_B)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("aria-pressed", "true");
    // A refusal changes nothing on screen: no optimistic removal, no invented count, no notice.
    expect(screen.getByText("3 people")).toBeInTheDocument();
    expect(screen.getByText("Acme workspace")).toBeInTheDocument();
    expect(screen.queryByText(/^Revoked /)).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Revoke grant" })).toBeEnabled());
  });

  it("shows the persist failure code and claims no success", async () => {
    mocks.revokeWorkspaceDevice.mockRejectedValue(new HttpError(500, "workspace_persist_failed"));
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    const persistAlert = await screen.findByRole("alert");
    expect(persistAlert).toHaveAttribute("title", "workspace_persist_failed");
    expect(persistAlert).toHaveTextContent(/Could not revoke the device grant/);
    expect(screen.getByText(SHORT_B)).toBeInTheDocument();
    expect(screen.queryByText(/^Revoked /)).not.toBeInTheDocument();
    // The failed write did not touch the view either: the row is still armed, count unchanged.
    expect(screen.getByText(/Revoke this device's grant\?/)).toBeInTheDocument();
    expect(screen.getByText("3 people")).toBeInTheDocument();
  });

  it("locks the other writes while a revoke is in flight", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [DEVICE_B, DEVICE_C] });
    let resolveRevoke!: (answer: WorkspaceView) => void;
    mocks.revokeWorkspaceDevice.mockReturnValue(
      new Promise<WorkspaceView>((resolve) => {
        resolveRevoke = resolve;
      })
    );
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.change(await screen.findByLabelText("Allow a machine"), {
      target: { value: DEVICE_A }
    });
    expect(screen.getByRole("button", { name: "Allow" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    await waitFor(() => expect(mocks.revokeWorkspaceDevice).toHaveBeenCalledWith(DEVICE_B));
    const revokingButton = screen.getByRole("button", { name: "Revoking…" });
    expect(revokingButton).toBeDisabled();
    expect(revokingButton).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("button", { name: REVOKE_WORKSHOP })).toBeDisabled();
    expect(screen.getByRole("button", { name: REVOKE_WORKSHOP })).toHaveAttribute(
      "aria-disabled",
      "true"
    );
    expect(screen.getByRole("button", { name: `Revoke grant for ${SHORT_C}` })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Open" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Strict" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Allow" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Cancel" })).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("region", { name: "Allowed machines" })).toHaveAttribute(
      "aria-busy",
      "true"
    );
    // Attempts to start another whole-view write while the revoke is unanswered do nothing: the
    // controls are disabled and the handlers refuse an overlapping write.
    fireEvent.click(screen.getByRole("button", { name: "Strict" }));
    fireEvent.click(screen.getByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Allow" }));
    expect(mocks.setWorkspacePolicy).not.toHaveBeenCalled();
    expect(mocks.grantWorkspaceDevice).not.toHaveBeenCalled();
    expect(mocks.revokeWorkspaceDevice).toHaveBeenCalledTimes(1);
    // The answer is the whole view: the page adopts the server's facts and deletes nothing
    // optimistically before it arrives.
    await act(async () =>
      resolveRevoke({ ...view, name: "After the revoke", principals: 5, granted: [DEVICE_C] })
    );
    expect(await screen.findByText(`Revoked ${SHORT_B}.`)).toBeInTheDocument();
    expect(screen.getByText("After the revoke")).toBeInTheDocument();
    expect(screen.getByText("5 people")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open" })).toBeEnabled();
    expect(screen.getByRole("region", { name: "Allowed machines" })).toHaveAttribute(
      "aria-busy",
      "false"
    );
  });

  it("keeps the revoke row inert while a policy switch is in flight", async () => {
    let resolvePolicy!: (answer: WorkspaceView) => void;
    mocks.setWorkspacePolicy.mockReturnValue(
      new Promise<WorkspaceView>((resolve) => {
        resolvePolicy = resolve;
      })
    );
    mocks.revokeWorkspaceDevice.mockResolvedValue({
      ...view,
      policy: "strict",
      name: "After the revoke",
      principals: 4,
      granted: []
    });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Strict" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm switch" }));
    await waitFor(() => expect(mocks.setWorkspacePolicy).toHaveBeenCalledWith("strict"));
    // Two whole-view writes must never be in flight: the armed confirmation cannot be pressed,
    // and the row cannot be armed afresh while the switch is unanswered.
    const revokeConfirm = screen.getByRole("button", { name: "Revoke grant" });
    expect(revokeConfirm).toBeDisabled();
    expect(revokeConfirm).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("button", { name: REVOKE_WORKSHOP })).toBeDisabled();
    const cancels = screen.getAllByRole("button", { name: "Cancel" });
    expect(cancels).toHaveLength(2);
    for (const cancel of cancels) expect(cancel).toBeDisabled();
    fireEvent.click(revokeConfirm);
    fireEvent.click(screen.getByRole("button", { name: REVOKE_WORKSHOP }));
    expect(mocks.revokeWorkspaceDevice).not.toHaveBeenCalled();
    await act(async () =>
      resolvePolicy({ ...view, policy: "strict", name: "After the switch", principals: 5 })
    );
    // The switch's answer is on screen, untouched by a revoke that never started.
    expect(screen.getByText("After the switch")).toBeInTheDocument();
    expect(screen.getByText("5 people")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Strict" })).toHaveAttribute("aria-pressed", "true");
    expect(mocks.revokeWorkspaceDevice).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Revoke grant" })).toBeEnabled();
    // The armed revoke is live again, and its own answer is then what the view shows.
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    expect(await screen.findByText(`Revoked ${SHORT_B}.`)).toBeInTheDocument();
    expect(screen.getByText("After the revoke")).toBeInTheDocument();
    expect(screen.getByText("4 people")).toBeInTheDocument();
    expect(mocks.revokeWorkspaceDevice).toHaveBeenCalledTimes(1);
  });

  it("keeps the revoke row inert while a grant is in flight", async () => {
    let resolveGrant!: (answer: WorkspaceView) => void;
    mocks.grantWorkspaceDevice.mockReturnValue(
      new Promise<WorkspaceView>((resolve) => {
        resolveGrant = resolve;
      })
    );
    mocks.revokeWorkspaceDevice.mockResolvedValue({ ...view, granted: [DEVICE_C] });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.change(screen.getByLabelText("Allow a machine"), { target: { value: DEVICE_A } });
    fireEvent.click(screen.getByRole("button", { name: "Allow" }));
    await waitFor(() => expect(mocks.grantWorkspaceDevice).toHaveBeenCalledWith(DEVICE_A));
    const revokeConfirm = screen.getByRole("button", { name: "Revoke grant" });
    expect(revokeConfirm).toBeDisabled();
    expect(revokeConfirm).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("button", { name: REVOKE_WORKSHOP })).toBeDisabled();
    // The policy switch is the third whole-view write: the grant locks it too.
    expect(screen.getByRole("button", { name: "Strict" })).toBeDisabled();
    fireEvent.click(revokeConfirm);
    fireEvent.click(screen.getByRole("button", { name: REVOKE_WORKSHOP }));
    expect(mocks.revokeWorkspaceDevice).not.toHaveBeenCalled();
    await act(async () =>
      resolveGrant({
        ...view,
        name: "After the grant",
        principals: 5,
        granted: [DEVICE_B, DEVICE_A]
      })
    );
    expect(screen.getByText("After the grant")).toBeInTheDocument();
    expect(screen.getByText("5 people")).toBeInTheDocument();
    expect(mocks.revokeWorkspaceDevice).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Revoke grant" })).toBeEnabled();
  });

  it("keeps an open switch confirmation inert while a revoke is in flight", async () => {
    let resolveRevoke!: (answer: WorkspaceView) => void;
    mocks.revokeWorkspaceDevice.mockReturnValue(
      new Promise<WorkspaceView>((resolve) => {
        resolveRevoke = resolve;
      })
    );
    render(<WorkspaceAdmin devices={[machine]} />);
    // Both confirmations are on screen before the write starts: the policy switch was armed
    // first, then the row, then the revoke confirm.
    fireEvent.click(await screen.findByRole("button", { name: "Strict" }));
    fireEvent.click(screen.getByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    await waitFor(() => expect(mocks.revokeWorkspaceDevice).toHaveBeenCalledWith(DEVICE_B));
    const switchNotice = screen.getByText(/Switch to Strict\?/).closest(".notice") as HTMLElement;
    const confirmSwitch = within(switchNotice).getByRole("button", { name: "Confirm switch" });
    const cancelSwitch = within(switchNotice).getByRole("button", { name: "Cancel" });
    // The armed switch is not a way around the single flight: neither its confirm nor its own
    // Cancel may act while the revoke is unanswered.
    expect(confirmSwitch).toBeDisabled();
    expect(cancelSwitch).toBeDisabled();
    fireEvent.click(confirmSwitch);
    fireEvent.click(cancelSwitch);
    expect(mocks.setWorkspacePolicy).not.toHaveBeenCalled();
    expect(screen.getByText(/Switch to Strict\?/)).toBeInTheDocument();
    await act(async () =>
      resolveRevoke({ ...view, name: "After the revoke", principals: 6, granted: [] })
    );
    expect(await screen.findByText(`Revoked ${SHORT_B}.`)).toBeInTheDocument();
    expect(screen.getByText("After the revoke")).toBeInTheDocument();
    expect(screen.getByText("6 people")).toBeInTheDocument();
    // The switch confirmation survived the revoke's answer and is live again; cancelling it
    // still writes nothing.
    const liveSwitchNotice = screen.getByText(/Switch to Strict\?/).closest(".notice") as HTMLElement;
    expect(within(liveSwitchNotice).getByRole("button", { name: "Confirm switch" })).toBeEnabled();
    expect(within(liveSwitchNotice).getByRole("button", { name: "Cancel" })).toBeEnabled();
    fireEvent.click(within(liveSwitchNotice).getByRole("button", { name: "Cancel" }));
    expect(mocks.setWorkspacePolicy).not.toHaveBeenCalled();
    expect(screen.queryByText(/Switch to Strict\?/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("aria-pressed", "true");
  });

  it("keeps only one row's question open at a time", async () => {
    mocks.workspace.mockResolvedValue({ ...view, policy: "strict", granted: [DEVICE_B, DEVICE_C] });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    expect(screen.getByText(/Under Strict, workshop is refused on its next request/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: `Revoke grant for ${SHORT_C}` }));
    expect(screen.getAllByText(/Revoke this device's grant\?/)).toHaveLength(1);
    expect(screen.queryByText(/Under Strict, workshop is refused/)).not.toBeInTheDocument();
    expect(screen.getByText(new RegExp(`Under Strict, ${SHORT_C} is refused`))).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Revoke grant" })).toHaveLength(1);
  });

  it("treats an already-revoked row as success, because the server's view is the truth", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [DEVICE_B, DEVICE_C] });
    mocks.revokeWorkspaceDevice.mockResolvedValue({
      ...view,
      principals: 7,
      granted: [DEVICE_C, DEVICE_D]
    });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    expect(await screen.findByText(`Revoked ${SHORT_B}.`)).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: REVOKE_WORKSHOP })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: `Revoke grant for ${SHORT_C}` })).toBeInTheDocument();
    // The answer carried a row the local view never had and a new principal count: only the
    // server's whole view can explain both.
    expect(screen.getByRole("button", { name: `Revoke grant for ${SHORT_D}` })).toBeInTheDocument();
    expect(screen.getByText("7 people")).toBeInTheDocument();
  });

  it("clears the last revoke's notice when the next row is armed", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [DEVICE_B, DEVICE_C] });
    mocks.revokeWorkspaceDevice.mockResolvedValue({ ...view, granted: [DEVICE_C] });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    expect(await screen.findByText(`Revoked ${SHORT_B}.`)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: `Revoke grant for ${SHORT_C}` }));
    expect(screen.queryByText(`Revoked ${SHORT_B}.`)).not.toBeInTheDocument();
  });

  it("clears a failed revoke's refusal when the question is cancelled", async () => {
    mocks.revokeWorkspaceDevice.mockRejectedValue(new HttpError(500, "workspace_persist_failed"));
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    const persistAlert = await screen.findByRole("alert");
    expect(persistAlert).toHaveAttribute("title", "workspace_persist_failed");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("announces the row question without wrapping its buttons in the live region", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    const status = screen.getByRole("status");
    expect(status).toHaveTextContent(/Revoke this device's grant\?/);
    expect(within(status).queryByRole("button")).not.toBeInTheDocument();
  });

  it("marks the row trigger expanded while its question is open", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    const trigger = await screen.findByRole("button", { name: REVOKE_WORKSHOP });
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(trigger);
    const question = screen.getByText(/Revoke this device's grant\?/);
    expect(trigger).toHaveAttribute("aria-expanded", "true");
    expect(trigger).toHaveAttribute("aria-controls", question.id);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(trigger).toHaveAttribute("aria-expanded", "false");
    expect(trigger).not.toHaveAttribute("aria-controls");
  });

  it("returns focus to the row trigger when the question is cancelled", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    const trigger = await screen.findByRole("button", { name: REVOKE_WORKSHOP });
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(trigger).toHaveFocus();
  });

  it("moves focus to the success notice when the revoked row disappears", async () => {
    mocks.revokeWorkspaceDevice.mockResolvedValue({ ...view, granted: [] });
    render(<WorkspaceAdmin devices={[machine]} />);
    fireEvent.click(await screen.findByRole("button", { name: REVOKE_WORKSHOP }));
    fireEvent.click(screen.getByRole("button", { name: "Revoke grant" }));
    const notice = await screen.findByText(`Revoked ${SHORT_B}.`);
    expect(notice).toHaveFocus();
  });
});
