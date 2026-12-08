// The Access page's workspace section: the profile in force is the server's answer, a policy
// switch is confirmed before it writes, and every refusal keeps the server's own code on screen.
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { WorkspaceAdmin } from "./WorkspaceAdmin";
import { HttpError, type Device, type WorkspaceView } from "./api";

const mocks = vi.hoisted(() => ({
  workspace: vi.fn(),
  setWorkspacePolicy: vi.fn(),
  grantWorkspaceDevice: vi.fn()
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
  mocks.workspace.mockResolvedValue(view);
});

describe("WorkspaceAdmin", () => {
  it("shows the policy in force, the principal count and the granted devices", async () => {
    render(<WorkspaceAdmin devices={[machine]} />);
    expect(await screen.findByText("3 principals")).toBeInTheDocument();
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
    expect(await screen.findByText("3 principals")).toBeInTheDocument();
  });

  it("draws an empty grant list as a sentence, not a blank", async () => {
    mocks.workspace.mockResolvedValue({ ...view, granted: [] });
    render(<WorkspaceAdmin />);
    expect(await screen.findByText(/No devices granted/)).toBeInTheDocument();
  });

  it("surfaces a refused read with the server's code and retries it", async () => {
    mocks.workspace.mockRejectedValueOnce(
      new HttpError(403, "workspace_policy_denied", "Only an admin of this workspace may read it.")
    );
    render(<WorkspaceAdmin />);
    expect(await screen.findByText(/workspace_policy_denied/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByText("3 principals")).toBeInTheDocument();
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

  it("surfaces a refused policy switch with the server's code", async () => {
    mocks.setWorkspacePolicy.mockRejectedValue(
      new HttpError(403, "workspace_policy_denied", "Only an admin of this workspace may change it.")
    );
    render(<WorkspaceAdmin />);
    fireEvent.click(await screen.findByRole("button", { name: "Strict" }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm switch" }));
    expect(await screen.findByText(/workspace_policy_denied/)).toBeInTheDocument();
    // The refusal changed nothing: the view still reports the profile in force.
    expect(screen.getByRole("button", { name: "Open" })).toHaveAttribute("aria-pressed", "true");
  });

  it("grants a device through the route and shows the answer's grant list", async () => {
    const granted = "c".repeat(64);
    mocks.grantWorkspaceDevice.mockResolvedValue({ ...view, granted: [...view.granted, granted] });
    render(<WorkspaceAdmin />);
    const input = await screen.findByLabelText("Grant a device");
    // The id is canonicalised before it is sent: the server's canonical form is lowercase.
    fireEvent.change(input, { target: { value: granted.toUpperCase() } });
    fireEvent.click(screen.getByRole("button", { name: "Grant device" }));
    await waitFor(() => expect(mocks.grantWorkspaceDevice).toHaveBeenCalledWith(granted));
    expect(await screen.findByText(new RegExp(`Granted ${granted.slice(0, 10)}`))).toBeInTheDocument();
    expect(input).toHaveValue("");
  });

  it("surfaces a refused grant with the server's code", async () => {
    mocks.grantWorkspaceDevice.mockRejectedValue(
      new HttpError(404, "workspace_device_denied", "No such device in this workspace.")
    );
    render(<WorkspaceAdmin />);
    fireEvent.change(await screen.findByLabelText("Grant a device"), {
      target: { value: "d".repeat(64) }
    });
    fireEvent.click(screen.getByRole("button", { name: "Grant device" }));
    expect(await screen.findByText(/workspace_device_denied/)).toBeInTheDocument();
  });

  it("bounds the grant input to the id's length and refuses a short id", async () => {
    render(<WorkspaceAdmin />);
    const input = await screen.findByLabelText("Grant a device");
    expect(input).toHaveAttribute("maxlength", "64");
    const submit = screen.getByRole("button", { name: "Grant device" });
    expect(submit).toBeDisabled();
    fireEvent.change(input, { target: { value: "a".repeat(63) } });
    expect(submit).toBeDisabled();
    fireEvent.change(input, { target: { value: "a".repeat(64) } });
    expect(submit).toBeEnabled();
    expect(screen.getByText(/64 hexadecimal characters \(64\/64\)/)).toBeInTheDocument();
  });
});
