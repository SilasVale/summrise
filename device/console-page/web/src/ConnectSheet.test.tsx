import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { HttpError, type Created, type Device, type LiveTool, type TokenMeta } from "./api";
import { ConnectSheet } from "./ConnectSheet";
import { exactMoment } from "./format";

const mocks = vi.hoisted(() => ({
  liveTools: vi.fn(),
  tokens: vi.fn(),
  createToken: vi.fn(),
  rotateToken: vi.fn(),
  revokeToken: vi.fn()
}));

// The live read's failure state, as the mocked hook hands it to the form: an offline machine's
// 503 (error + offline) and a list the console could not read. A test sets it; `beforeEach` resets.
const liveState = vi.hoisted(() => ({
  error: null as string | null,
  offline: false,
  loading: false,
  retrying: false,
  retry: vi.fn()
}));

// The registry `/tools` answer, as the mocked catalogue hook hands it to the form. A test may
// replace it with unread (`null`) flags to exercise the honest unknown sentence.
const catalogue = vi.hoisted(() => ({
  tools: [] as { name: string; destructive: boolean | null }[]
}));

vi.mock("./api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./api")>();
  return {
    ...actual,
    api: {
      ...actual.api,
      tokens: mocks.tokens,
      createToken: mocks.createToken,
      rotateToken: mocks.rotateToken,
      revokeToken: mocks.revokeToken
    }
  };
});

vi.mock("./useLiveTools", () => ({
  // The live catalogue belongs to a machine; the fleet form (no device) has none.
  useLiveTools: (deviceId: string | null) => ({
    tools: deviceId === null ? [] : mocks.liveTools(),
    stale: false,
    error: deviceId === null ? null : liveState.error,
    offline: deviceId === null ? false : liveState.offline,
    loading: deviceId === null ? false : liveState.loading,
    retrying: deviceId === null ? false : liveState.retrying,
    retried: null,
    retry: liveState.retry
  })
}));

vi.mock("./useToolCatalogue", () => ({
  // A stable array: the real hook returns state, and an effect that depends on it must not re-run
  // every render.
  useToolCatalogue: () => catalogue.tools
}));

const WORKSHOP: Device = {
  id: "dev-workshop",
  name: "workshop",
  online: true,
  version: "0.3.42",
  last_seen_ms: 1
};

function tool(name: string, capability: string, destructive: boolean): LiveTool {
  return {
    name,
    description: "",
    inputSchema: { type: "object", properties: {} },
    source: "builtin",
    capability,
    destructive
  };
}

const TOOLS = [tool("files.read", "files", false), tool("terminal.write", "terminal", true)];

const ATTIC: Device = {
  id: "dev-attic",
  name: "attic",
  online: true,
  version: "0.3.42",
  last_seen_ms: 2
};

function tokenMeta(overrides: Partial<TokenMeta> = {}): TokenMeta {
  return {
    id: "tok-device",
    name: "laptop",
    device_id: WORKSHOP.id,
    tools: ["files.read"],
    allow_destructive: false,
    created_at_ms: Date.UTC(2026, 10, 1),
    ...overrides
  };
}

const CREATED: Created = {
  id: "tok-1",
  name: "laptop",
  device_id: WORKSHOP.id,
  tools: ["files.read", "terminal.write"],
  allow_destructive: false,
  created_at_ms: Date.UTC(2026, 10, 2),
  token: "srm_" + "a".repeat(64)
};

beforeEach(() => {
  catalogue.tools = [
    { name: "files.read", destructive: false },
    { name: "terminal.write", destructive: true }
  ];
  liveState.error = null;
  liveState.offline = false;
  liveState.loading = false;
  liveState.retrying = false;
  liveState.retry.mockReset();
  mocks.liveTools.mockReturnValue(TOOLS);
  mocks.tokens.mockResolvedValue([]);
  mocks.createToken.mockReset();
  mocks.rotateToken.mockReset();
  mocks.revokeToken.mockReset();
  mocks.createToken.mockResolvedValue(CREATED);
});

/** The mint form. It is a door behind `New token` once the registry has a credential (backlog item
 *  3), so asking for the form opens it first; with an empty registry it is already open. */
function tokenForm(): HTMLElement {
  const form = document.querySelector(".token-create");
  if (!form) {
    const door = document.querySelector<HTMLButtonElement>(".token-list-head button");
    if (!door) throw new Error("the token list drew no New token door");
    fireEvent.click(door);
  }
  const opened = document.querySelector(".token-create");
  if (!opened) throw new Error("the New token door drew no form");
  return opened as HTMLElement;
}

function draw(overrides: Record<string, unknown> = {}) {
  const onClose = vi.fn();
  const view = render(
    <ConnectSheet
      device={WORKSHOP}
      devices={[WORKSHOP]}
      initialSection="endpoint"
      onClose={onClose}
      {...overrides}
    />
  );
  return { ...view, onClose };
}

describe("A3 Access presentation", () => {
  it("uses section headings beneath the Access page heading", async () => {
    draw({ presentation: "page" });
    expect(screen.getByRole("heading", { name: "MCP endpoint", level: 2 })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    expect(await screen.findByRole("heading", { name: "Existing tokens", level: 2 })).toBeInTheDocument();
    // The mint form opens only once the token read resolves empty (openForm in ConnectSheet),
    // while the Existing tokens heading is part of the shell that draws during that read — so
    // the wait must target the Create heading itself, not the shell heading before it.
    expect(await screen.findByRole("heading", { name: "Create a token", level: 2 })).toBeInTheDocument();
  });
  it("embeds the same keyboard-operated sections without a dialog or body lock", () => {
    const previousOverflow = document.body.style.overflow;
    draw({ presentation: "page" });
    expect(screen.getByRole("region", { name: "Access" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(document.body.style.overflow).toBe(previousOverflow);
    const endpoint = screen.getByRole("tab", { name: "Endpoint" });
    endpoint.focus();
    fireEvent.keyDown(endpoint, { key: "ArrowRight" });
    expect(screen.getByRole("tab", { name: "Clients and tokens" })).toHaveFocus();
    expect(screen.getByRole("tab", { name: "Clients and tokens" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByText(/deepseek-ai\/dsh-mcp-client/)).toBeInTheDocument();
  });

  it("keeps revoke cancel-first and restores the page action's focus", async () => {
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    const previousOverflow = document.body.style.overflow;
    draw({ presentation: "page", initialSection: "tokens" });
    const revoke = await screen.findByRole("button", { name: "Revoke" });
    revoke.focus();
    fireEvent.click(revoke);
    const confirmation = screen.getByRole("dialog", { name: 'Revoke "laptop"?' });
    expect(within(confirmation).getByRole("button", { name: "Cancel" })).toHaveFocus();
    expect(mocks.revokeToken).not.toHaveBeenCalled();
    fireEvent.click(within(confirmation).getByRole("button", { name: "Cancel" }));
    expect(revoke).toHaveFocus();
    expect(document.body.style.overflow).toBe(previousOverflow);
    expect(mocks.revokeToken).not.toHaveBeenCalled();
  });
});

describe("ConnectSheet native endpoint disclosure", () => {
  it.each([{ label: "online machine", device: WORKSHOP }, { label: "fleet", device: null }])(
    "leaves forward Tab after Copy available to the native disclosure for $label",
    ({ device }) => {
      draw({ device });
      const copy = screen.getByRole("button", { name: "Copy" });
      copy.focus();
      const tab = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
      fireEvent(copy, tab);
      // Native traversal/Space expansion belongs to Root's browser gate, not jsdom.
      expect(tab.defaultPrevented).toBe(false);
      expect(copy).toHaveFocus();
    }
  );

  it.each([{ label: "online machine", device: WORKSHOP }, { label: "fleet", device: null }])(
    "loops from the real disclosure boundary for $label",
    ({ device }) => {
      draw({ device });
      const summary = screen.getByText("Local loopback or through the console?", { selector: "summary" });
      const close = screen.getByRole("button", { name: "Close" });
      summary.focus();
      const tab = new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true });
      fireEvent(summary, tab);
      expect(tab.defaultPrevented).toBe(true);
      expect(close).toHaveFocus();
      fireEvent.keyDown(close, { key: "Tab", shiftKey: true, cancelable: true });
      expect(summary).toHaveFocus();
    }
  );
});

describe("ConnectSheet keyboard tabs", () => {
  it("keeps only the selected section in the tab order and labels its panel", () => {
    draw();
    const tabs = within(screen.getByRole("tablist", { name: "Connect sections" })).getAllByRole("tab");
    expect(tabs.map((tab) => tab.tabIndex)).toEqual([0, -1]);
    const panel = screen.getByRole("tabpanel", { name: "Endpoint" });
    expect(tabs[0].id).not.toBe("");
    expect(panel).toHaveAttribute("aria-labelledby", tabs[0].id);
    expect(tabs[0]).toHaveAttribute("aria-controls", panel.id);
  });

  it.each([
    ["Endpoint", "ArrowRight", "Clients and tokens"],
    ["Endpoint", "ArrowLeft", "Clients and tokens"],
    ["Clients and tokens", "Home", "Endpoint"],
    ["Endpoint", "End", "Clients and tokens"]
  ])("moves from %s with %s to %s", async (from, key, to) => {
    draw();
    const tabs = screen.getByRole("tablist", { name: "Connect sections" });
    const start = within(tabs).getByRole("tab", { name: from });
    fireEvent.click(start);
    start.focus();
    fireEvent.keyDown(start, { key });
    const selected = within(tabs).getByRole("tab", { name: to });
    expect(selected).toHaveFocus();
    expect(selected).toHaveAttribute("aria-selected", "true");
    expect(selected.tabIndex).toBe(0);
    expect(start.tabIndex).toBe(-1);
    expect(screen.getByRole("tabpanel", { name: to })).toBeInTheDocument();
    if (to === "Clients and tokens") await screen.findByText(/none has been created yet/);
  });

  it("moves through client tabs with arrows, Home and End and labels the configuration", () => {
    draw({ initialSection: "clients" });
    const tabs = screen.getByRole("tablist", { name: "Client" });
    expect(within(tabs).getAllByRole("tab").map((tab) => tab.tabIndex)).toEqual([0, -1, -1, -1]);
    const dsh = within(tabs).getByRole("tab", { name: "DSH" });
    dsh.focus();
    for (const [key, name] of [["ArrowRight", "Claude"], ["End", "Cursor"], ["ArrowRight", "DSH"], ["ArrowLeft", "Cursor"], ["Home", "DSH"]]) {
      fireEvent.keyDown(document.activeElement as HTMLElement, { key });
      const selected = within(tabs).getByRole("tab", { name });
      expect(selected).toHaveFocus();
      expect(selected).toHaveAttribute("aria-selected", "true");
      const panel = screen.getByRole("tabpanel", { name });
      expect(panel).toHaveAttribute("aria-labelledby", selected.id);
      expect(selected).toHaveAttribute("aria-controls", panel.id);
    }
  });
});

describe("ConnectSheet confirmations", () => {
  it.each(["Rotate", "Revoke"])("cancels %s with Escape or Cancel and returns to the token action", async (action) => {
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    draw({ initialSection: "tokens" });
    const trigger = await screen.findByRole("button", { name: action });
    trigger.focus();
    fireEvent.click(trigger);
    let dialog = screen.getByRole("dialog", { name: `${action} "laptop"?` });
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toHaveFocus();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(dialog).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
    fireEvent.click(trigger);
    dialog = screen.getByRole("dialog", { name: `${action} "laptop"?` });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(dialog).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
    expect(mocks.rotateToken).not.toHaveBeenCalled();
    expect(mocks.revokeToken).not.toHaveBeenCalled();
  });

  it("keeps a busy revoke confirmation and its sheet open until the answer arrives", async () => {
    let finish!: () => void;
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    mocks.revokeToken.mockReturnValue(new Promise<void>((resolve) => { finish = resolve; }));
    const { onClose } = draw({ initialSection: "tokens" });
    fireEvent.click(await screen.findByRole("button", { name: "Revoke" }));
    const dialog = screen.getByRole("dialog", { name: 'Revoke "laptop"?' });
    fireEvent.click(within(dialog).getByRole("button", { name: "Revoke token" }));
    expect(within(dialog).getByRole("button", { name: "Revoking…" })).toBeDisabled();
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeDisabled();
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.mouseDown(screen.getByTestId("sheet-scrim"));
    fireEvent.click(screen.getByRole("button", { name: "Close", hidden: true }));
    expect(dialog).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
    expect(mocks.revokeToken).toHaveBeenCalledTimes(1);
    await act(async () => finish());
    expect(screen.queryByRole("dialog", { name: 'Revoke "laptop"?' })).not.toBeInTheDocument();
    expect(screen.getByRole("dialog", { name: "Connect a client" })).toBeInTheDocument();
  });
});

describe("ConnectSheet", () => {
  it("switches between the endpoint, the four clients and the tokens", () => {
    draw();

    expect(screen.getByRole("dialog", { name: "Connect a client" })).toBeInTheDocument();
    expect(
      screen.getByText(`http://localhost:3000/mcp/${WORKSHOP.id}`)
    ).toBeInTheDocument();
    expect(screen.getByText(/A token is the credential/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    const config = screen.getByText(/deepseek-ai\/dsh-mcp-client/);
    expect(config).toHaveTextContent("Bearer <token>");
    fireEvent.click(screen.getByRole("tab", { name: "Claude" }));
    expect(screen.getByText(/claude mcp add --transport http summrise/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    // **THE LIST IS FIRST (backlog item 3).** With a registry the sheet opens on the credentials,
    // and the mint form is one press behind `New token`.
    expect(screen.getByRole("heading", { name: "Existing tokens" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Create a token" })).toBeNull();
    tokenForm();
    expect(screen.getByRole("heading", { name: "Create a token" })).toBeInTheDocument();
    expect(screen.getByText(/2 tools · 1 can change this machine/)).toBeInTheDocument();
    // One credential list, not a device list with a fleet list folded into a disclosure.
    expect(screen.queryByText("Fleet tokens")).not.toBeInTheDocument();
    expect(document.querySelector("details.fleet-token-disclosure")).toBeNull();
  });

  it("opens on Tokens when the account menu asked for it, under the sheet's one name", () => {
    draw({ initialSection: "tokens" });
    expect(screen.getByRole("dialog", { name: "Connect a client" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Existing tokens" })).toBeInTheDocument();
    tokenForm();
    expect(screen.getByRole("heading", { name: "Create a token" })).toBeInTheDocument();
  });

  it.each(["sheet", "page"] as const)("creates a token once and forgets it after leaving the %s presentation", async (presentation) => {
    const first = draw({ presentation });
    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    // The approved default (architecture of record §4.7): opening the form is consent to
    // destructive tools, and the sentence below the toggle says so.
    expect(
      within(tokenForm()).getByRole("checkbox", { name: "Allow destructive tools" })
    ).toBeChecked();
    expect(
      within(tokenForm()).getByText("This token allows destructive tools.")
    ).toBeInTheDocument();
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), { target: { value: "laptop" } });
    fireEvent.click(screen.getByRole("button", { name: "Create token" }));

    await waitFor(() =>
      expect(mocks.createToken).toHaveBeenCalledWith({
        name: "laptop",
        device_id: WORKSHOP.id,
        tools: ["files.read", "terminal.write"],
        allow_destructive: true
      })
    );
    expect(await screen.findByText("Copy this token now. It is not shown again.")).toBeInTheDocument();
    expect(screen.getByText(CREATED.token)).toBeInTheDocument();

    first.unmount();
    draw({ presentation });
    expect(document.body.textContent).not.toContain(CREATED.token);
    expect(screen.queryByText("Copy this token now. It is not shown again.")).not.toBeInTheDocument();
  });

  it("includes the control-plane transaction tools in the default all-tools preset", async () => {
    // A record minted from this form must carry the three verbs that group work, even though the
    // device's answer predates them: the default preset is the whole catalogue, and the catalogue
    // the form falls back to includes the control plane.
    mocks.liveTools.mockReturnValue([]);
    catalogue.tools = [
      { name: "files.read", destructive: false },
      { name: "txn.begin", destructive: false },
      { name: "txn.commit", destructive: false },
      { name: "txn.abort", destructive: false }
    ];
    draw({ initialSection: "tokens" });
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), {
      target: { value: "grouped" }
    });
    fireEvent.click(within(tokenForm()).getByRole("button", { name: "Create token" }));

    await waitFor(() =>
      expect(mocks.createToken).toHaveBeenCalledWith({
        name: "grouped",
        device_id: WORKSHOP.id,
        tools: ["files.read", "txn.begin", "txn.commit", "txn.abort"],
        allow_destructive: true
      })
    );
  });

  it("mints without destructive consent when the operator turns it off", async () => {
    draw({ initialSection: "tokens" });
    const consent = within(tokenForm()).getByRole("checkbox", {
      name: "Allow destructive tools"
    });
    expect(consent).toBeChecked();
    fireEvent.click(consent);
    expect(consent).not.toBeChecked();
    expect(within(tokenForm()).queryByText(/This token allows destructive tools/)).toBeNull();
    // The explanation of what unticking means stays on screen while it is off.
    expect(
      within(tokenForm()).getByText(
        "Without this, tools marked destructive are refused. Other tools still need their documented session and transaction prerequisites."
      )
    ).toBeInTheDocument();
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), {
      target: { value: "no-destructive" }
    });
    fireEvent.click(within(tokenForm()).getByRole("button", { name: "Create token" }));

    await waitFor(() =>
      expect(mocks.createToken).toHaveBeenCalledWith({
        name: "no-destructive",
        device_id: WORKSHOP.id,
        tools: ["files.read", "terminal.write"],
        allow_destructive: false
      })
    );
  });

  it("offers Non-destructive and Choose tools presets, and scopes the token to what is chosen", async () => {
    draw({ initialSection: "tokens" });
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), { target: { value: "read" } });

    fireEvent.click(within(tokenForm()).getByRole("button", { name: "Non-destructive" }));
    expect(within(tokenForm()).getByText(/1 tool · 0 can change this machine/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Create token" }));
    await waitFor(() =>
      expect(mocks.createToken).toHaveBeenCalledWith(
        expect.objectContaining({ name: "read", tools: ["files.read"] })
      )
    );
  });

  it("opens the full scope grid only behind Choose tools", () => {
    draw({ initialSection: "tokens" });
    expect(within(tokenForm()).queryByRole("checkbox", { name: "terminal.write" })).not.toBeInTheDocument();
    fireEvent.click(within(tokenForm()).getByRole("button", { name: "Choose tools…" }));
    const grid = within(tokenForm()).getByRole("checkbox", { name: "terminal.write" });
    expect(grid).toBeChecked();
    fireEvent.click(grid);
    expect(grid).not.toBeChecked();
    expect(within(tokenForm()).getByText(/1 tool · 0 can change this machine/)).toBeInTheDocument();
  });

  it("shows the console's recovery sentence when the token is refused", async () => {
    mocks.createToken.mockRejectedValue(
      new HttpError(
        400,
        "unknown_tool",
        "the device does not advertise hello.greet; connect it and try again"
      )
    );
    draw({ initialSection: "tokens" });
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), { target: { value: "plugin" } });
    fireEvent.click(screen.getByRole("button", { name: "Create token" }));

    const refusal = await screen.findByTitle(
      "the device does not advertise hello.greet; connect it and try again"
    );
    expect(refusal).toBeInTheDocument();
    // D8: the Name field says it is invalid and names the sentence that explains why.
    const nameField = within(tokenForm()).getByLabelText("Name");
    expect(nameField).toHaveAttribute("aria-invalid", "true");
    expect(nameField).toHaveAttribute("aria-describedby", refusal.id);
  });

  it("rotates a token after naming the cost, then shows the new value once", async () => {
    mocks.tokens.mockResolvedValue([
      {
        id: "tok-1",
        name: "laptop",
        device_id: WORKSHOP.id,
        tools: ["files.read"],
        allow_destructive: false,
        created_at_ms: Date.UTC(2026, 10, 2)
      }
    ]);
    mocks.rotateToken.mockResolvedValue({ ...CREATED, token: "srm_" + "b".repeat(64) });
    draw({ initialSection: "tokens" });

    fireEvent.click(await screen.findByRole("button", { name: "Rotate" }));
    const dialog = await screen.findByRole("dialog", { name: 'Rotate "laptop"?' });
    expect(within(dialog).getByText(/stops working/)).toBeInTheDocument();
    expect(within(dialog).getByText(/shown once/)).toBeInTheDocument();
    expect(within(dialog).getByText(/keeps this token's name, machine scope/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Rotate token" }));

    await waitFor(() => expect(mocks.rotateToken).toHaveBeenCalledWith("tok-1"));
    expect(await screen.findByText("Copy this token now. It is not shown again.")).toBeInTheDocument();
    expect(screen.getByText("srm_" + "b".repeat(64))).toBeInTheDocument();
  });

  it("names the expiry policy the server applies before a rotate", async () => {
    // The dialog listed the name, scope, tools and destructive consent it keeps. The expiry was the
    // missing kept fact: the server gives the replacement a fresh period of the old lifetime, never
    // the old absolute date, and the date-only cell cannot show a change inside the same day.
    mocks.tokens.mockResolvedValue([
      tokenMeta({ expires_at_ms: new Date(2026, 11, 4, 9, 41, 5).getTime() })
    ]);
    draw({ initialSection: "tokens" });

    fireEvent.click(await screen.findByRole("button", { name: "Rotate" }));
    const dialog = await screen.findByRole("dialog", { name: 'Rotate "laptop"?' });

    expect(
      within(dialog).getByText(
        "The new token's expiry is a fresh period of the same length, counted from this rotation " +
          "— or never, if this token never expires."
      )
    ).toBeInTheDocument();
  });

  it("shows the new expiry the rotate response carries, with its exact moment", async () => {
    // Rotating a 30-day token hands the replacement a NEW absolute expiry (now + 30 days), which is
    // seconds away from the old one: the list's date-only cell reads the same day before and after.
    // The result panel therefore names the response's own `expires_at_ms`, not the old row.
    const oldExpiry = new Date(2026, 11, 4, 9, 41, 5).getTime();
    const newExpiry = new Date(2026, 11, 7, 4, 56, 21).getTime();
    mocks.tokens.mockResolvedValue([tokenMeta({ expires_at_ms: oldExpiry })]);
    mocks.rotateToken.mockResolvedValue({
      ...CREATED,
      created_at_ms: newExpiry - 30 * 86400_000,
      expires_at_ms: newExpiry,
      token: "srm_" + "b".repeat(64)
    });
    draw({ initialSection: "tokens" });

    fireEvent.click(await screen.findByRole("button", { name: "Rotate" }));
    const dialog = await screen.findByRole("dialog", { name: 'Rotate "laptop"?' });
    fireEvent.click(within(dialog).getByRole("button", { name: "Rotate token" }));

    expect(await screen.findByText("Copy this token now. It is not shown again.")).toBeInTheDocument();
    const created = document.querySelector(".created-token") as HTMLElement;
    expect(created.querySelector("time")).not.toBeNull();
    const expiry = created.querySelector("time") as HTMLTimeElement;
    expect(expiry).toHaveTextContent(/^2026-12-07 04:56$/);
    expect(expiry).toHaveAttribute("title", exactMoment(newExpiry));
    expect(expiry).toHaveAttribute("dateTime", new Date(newExpiry).toISOString());
  });

  it("revokes a token only after the confirmation names the consequence", async () => {
    mocks.tokens.mockResolvedValue([
      {
        id: "tok-1",
        name: "laptop",
        device_id: WORKSHOP.id,
        tools: ["files.read"],
        allow_destructive: false,
        created_at_ms: Date.UTC(2026, 10, 2)
      }
    ]);
    mocks.revokeToken.mockResolvedValue(undefined);
    draw({ initialSection: "tokens" });

    fireEvent.click(await screen.findByRole("button", { name: "Revoke" }));
    const dialog = await screen.findByRole("dialog", { name: 'Revoke "laptop"?' });
    expect(within(dialog).getByText(/cannot be recovered/)).toBeInTheDocument();
    expect(mocks.revokeToken).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Revoke token" }));

    await waitFor(() => expect(mocks.revokeToken).toHaveBeenCalledWith("tok-1"));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: 'Revoke "laptop"?' })).not.toBeInTheDocument());
  });

  it("keeps the fleet endpoint available when no machine is chosen", () => {
    draw({ device: null });
    expect(screen.getByText("http://localhost:3000/mcp/all")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    expect(screen.getByText(/spans the fleet/)).toBeInTheDocument();
    // The registry in this fixture has a credential, so the list draws first and the form is one
    // press behind `New token` (backlog item 3).
    tokenForm();
    expect(screen.getByRole("button", { name: "Create token" })).toBeInTheDocument();
    // With no current machine the only scope the form can mint is the fleet one.
    expect(screen.getByRole("button", { name: "all machines" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "this machine" })).toBeDisabled();
  });

  it("names the token kind the sheet's endpoint takes, and the other door's path once", () => {
    draw();

    const endpointCopy = screen.getByText(/takes a machine token created for workshop/);
    expect(endpointCopy).toHaveTextContent(
      "This endpoint takes a machine token created for workshop."
    );
    expect(endpointCopy).toHaveTextContent("A fleet token is accepted only at /mcp/all.");
    // audit-43 F11: the 90-character endpoint is written in the code box and nowhere else. The
    // other door is named by its path, so the two addresses cannot be compared line by line.
    expect(screen.getAllByText("http://localhost:3000/mcp/dev-workshop")).toHaveLength(1);
    expect(endpointCopy).not.toHaveTextContent("http://localhost:3000/mcp/dev-workshop");
    expect(endpointCopy).not.toHaveTextContent("http://localhost:3000/mcp/all");

    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    expect(
      screen.getByText(/takes a machine token created for workshop/)
    ).toBeInTheDocument();
  });

  it("names /mcp/all as the fleet sheet's door without printing the URL twice", () => {
    draw({ device: null });

    const endpointCopy = screen.getByText(/takes a fleet token/);
    expect(endpointCopy).toHaveTextContent("This endpoint takes a fleet token.");
    expect(endpointCopy).toHaveTextContent(
      "A machine token is accepted only at its own machine's URL, whose path is /mcp/<machine id>."
    );
    // The box is the one place the address is written; the paragraph does not repeat it.
    expect(screen.getAllByText("http://localhost:3000/mcp/all")).toHaveLength(1);
    expect(endpointCopy).not.toHaveTextContent("http://localhost:3000/mcp/all");

    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    expect(screen.getByText(/takes a fleet token/)).toBeInTheDocument();
  });

  it("says a fleet token minted on a machine sheet is used at /mcp/all", () => {
    draw({ initialSection: "tokens", devices: [WORKSHOP, ATTIC] });

    fireEvent.click(within(tokenForm()).getByRole("button", { name: "all machines" }));

    expect(screen.getByText(/This token is a fleet token/)).toHaveTextContent(
      "It is refused at this machine's URL, http://localhost:3000/mcp/dev-workshop."
    );
  });

  it("counts the fleet form's destructive tools from the served catalogue", () => {
    draw({ device: null, devices: [WORKSHOP, ATTIC], initialSection: "tokens" });

    // The registry's flags, not the embedded fallback's blanks: one of the two tools changes a
    // machine, and the fleet form states the same count its machine-selected sibling does.
    expect(
      within(tokenForm()).getByText(
        "2 tools · 1 can change this machine · one list for every machine in the token's scope"
      )
    ).toBeInTheDocument();
  });

  it("never claims zero when the catalogue's destructive flags were not read", () => {
    catalogue.tools = [
      { name: "files.read", destructive: null },
      { name: "terminal.write", destructive: null }
    ];
    draw({ device: null, devices: [WORKSHOP], initialSection: "tokens" });

    const count = within(tokenForm()).getByText(/2 tools ·/);
    expect(count).toHaveTextContent(
      "2 tools · the count of tools that can change a machine is read from a machine"
    );
    // The measured bug: the fallback's unread flags were printed as a fact of zero.
    expect(count.textContent).not.toContain("0 can change");
  });

  it("dims the endpoint and disables Copy while the machine is offline", () => {
    draw({ device: { ...WORKSHOP, online: false } });
    const copy = screen.getByRole("button", { name: "Copy" });
    expect(copy).toBeDisabled();
    expect(screen.getByText(`http://localhost:3000/mcp/${WORKSHOP.id}`)).toHaveClass("dim");
  });

  it("labels an offline machine's fallback count as the console registry's, on every preset", () => {
    // The measured DESKTOP-14RJCR8 shape: `/fleet/<id>/tools` answers 503, `/tools` answers the
    // 46-tool registry with 15 destructive flags, and the default preset printed the registry's
    // count as the machine's. The clock is pinned so the silence is exact.
    const now = Date.UTC(2026, 10, 6, 12, 0, 0);
    const clock = vi.spyOn(Date, "now").mockReturnValue(now);
    mocks.liveTools.mockReturnValue([]);
    liveState.error = "this machine is not connected; connect it, then try again";
    liveState.offline = true;
    catalogue.tools = Array.from({ length: 46 }, (_, index) => ({
      name: index < 15 ? `terminal.change${index}` : `files.read${index}`,
      destructive: index < 15
    }));
    const asleep: Device = {
      ...WORKSHOP,
      online: false,
      last_seen_ms: now - 2 * 3_600_000
    };

    try {
      draw({ device: asleep, devices: [asleep], initialSection: "tokens" });

      // The default preset is All tools: the fallback note is drawn before any Choose tools… press.
      expect(
        within(tokenForm()).getByText(
          "46 tools (console registry; the machine is offline) · 15 can change this machine"
        )
      ).toBeInTheDocument();
      expect(
        within(tokenForm()).getByText(
          "This token will cover workshop (offline, last seen 2h ago)."
        )
      ).toBeInTheDocument();
      expect(
        within(tokenForm()).getByText(/The machine is offline\. This form counts the static fallback/)
      ).toBeInTheDocument();

      // Non-destructive and the checklist keep the same note: it is about the catalogue, not the grid.
      for (const preset of ["Non-destructive", "Choose tools…"]) {
        fireEvent.click(within(tokenForm()).getByRole("button", { name: preset }));
        expect(
          within(tokenForm()).getByText(/This form counts the static fallback/)
        ).toBeInTheDocument();
      }
    } finally {
      clock.mockRestore();
    }
  });

  it("uses the last live list when the offline machine's list is already known", () => {
    // The hook keeps the last good catalogue across a failed read. That list is still the machine's
    // last one, so the count says where it came from and the static-fallback note does not apply.
    liveState.error = "this machine is not connected; connect it, then try again";
    liveState.offline = true;
    const asleep: Device = { ...WORKSHOP, online: false };

    draw({ device: asleep, devices: [asleep], initialSection: "tokens" });

    expect(
      within(tokenForm()).getByText(
        "2 tools (last tool list the console read; the machine is offline) · 1 can change this machine"
      )
    ).toBeInTheDocument();
    expect(within(tokenForm()).queryByText(/static fallback/)).not.toBeInTheDocument();
  });

  it("labels an online machine's unreadable live list as the console registry's", () => {
    // A machine the fleet still marks online can fail its live read (a device tool error); the
    // count is the registry's for the same reason, and the note does not call the machine offline.
    mocks.liveTools.mockReturnValue([]);
    liveState.error = "the machine's tool list could not be read";

    draw({ initialSection: "tokens" });

    expect(
      within(tokenForm()).getByText(
        "2 tools (console registry; the machine's live list could not be read) · 1 can change this machine"
      )
    ).toBeInTheDocument();
    expect(
      within(tokenForm()).getByText(
        /The machine's token list could not be read\. Retry, or check that the machine is online\./
      )
    ).toBeInTheDocument();
    expect(
      within(tokenForm()).getByText("This token will cover workshop.")
    ).toBeInTheDocument();
  });

  it("labels a registry count as reading the machine's live list, with no Retry yet", () => {
    // The read has not answered: the form may count the registry to stay usable, but it must say
    // that the machine's list is still on the wire rather than wear the count as the machine's.
    mocks.liveTools.mockReturnValue([]);
    liveState.loading = true;

    draw({ initialSection: "tokens" });

    expect(
      within(tokenForm()).getByText(
        "2 tools (console registry; reading the machine's live list) · 1 can change this machine"
      )
    ).toBeInTheDocument();
    expect(within(tokenForm()).queryByRole("button", { name: "Retry" })).toBeNull();
    expect(within(tokenForm()).queryByText(/static fallback/)).toBeNull();
  });

  it("draws one notice and one Retry for a failed live read, then reads again", () => {
    mocks.liveTools.mockReturnValue([]);
    liveState.error = "the machine's tool list could not be read";

    draw({ initialSection: "tokens" });

    const notice = within(tokenForm()).getByRole("status");
    expect(notice).toHaveTextContent(
      "The machine's token list could not be read. Retry, or check that the machine is online. This form counts the static fallback; " +
        "the console refuses a plugin tool it cannot verify."
    );
    expect(within(tokenForm()).getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    fireEvent.click(within(notice).getByRole("button", { name: "Retry" }));
    expect(liveState.retry).toHaveBeenCalledTimes(1);
  });

  it("says a failed refresh over the last live list, with one Retry", () => {
    // The hook keeps the last good catalogue: that list is still the machine's last one, so the
    // count names it and the failure is one notice rather than a fallback note.
    liveState.error = "the console could not read the machine's tools";

    draw({ initialSection: "tokens" });

    expect(
      within(tokenForm()).getByText(
        "2 tools (last tool list the console read; it could not be refreshed) · " +
          "1 can change this machine"
      )
    ).toBeInTheDocument();
    const notice = within(tokenForm()).getByRole("status");
    expect(notice).toHaveTextContent(
      "The machine's token list could not be read. Retry, or check that the machine is online. This form counts the last tool list " +
        "the console read."
    );
    expect(within(tokenForm()).queryByText(/static fallback/)).not.toBeInTheDocument();
    fireEvent.click(within(notice).getByRole("button", { name: "Retry" }));
    expect(liveState.retry).toHaveBeenCalledTimes(1);
  });

  it("drops the client block to a Copied sentence", async () => {
    const clipboard = { writeText: vi.fn().mockResolvedValue(undefined) };
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: clipboard });
    draw();
    fireEvent.click(screen.getByRole("tab", { name: "Clients and tokens" }));
    fireEvent.click(screen.getByRole("button", { name: "Copy configuration" }));
    expect(await screen.findByText("Copied. It is not shown again.")).toBeInTheDocument();
    expect(screen.queryByText(/deepseek-ai\/dsh-mcp-client/)).not.toBeInTheDocument();
    delete (navigator as { clipboard?: unknown }).clipboard;
  });
});

describe("ConnectSheet's one credential list", () => {
  it("shows a device token and a fleet token together, each with its reach, newest first", async () => {
    const deviceToken = tokenMeta();
    const fleetToken = tokenMeta({
      id: "tok-fleet",
      name: "dsh-fleet",
      device_id: "",
      device_ids: [WORKSHOP.id, ATTIC.id, "dev-a-third-machine"],
      tools: ["files.read", "terminal.write"],
      allow_destructive: true,
      created_at_ms: Date.UTC(2026, 10, 2)
    });
    // One registry carries both scopes; the list must not draw the same record twice and must
    // label each row by what the record can actually reach.
    mocks.tokens.mockResolvedValue([fleetToken, deviceToken]);

    draw({ initialSection: "tokens" });

    const deviceRow = await screen.findByRole("row", { name: /laptop/ });
    const fleetRow = screen.getByRole("row", { name: /dsh-fleet/ });
    expect(deviceRow).toHaveTextContent("device · /mcp/dev-workshop");
    expect(deviceRow).toHaveTextContent("this machine");
    expect(fleetRow).toHaveTextContent("fleet · /mcp/all");
    // **A ROW STATES WHAT DIFFERS (the twenty-sixth list, item 3).** The reach is a count here and
    // the machine names are the record's; the count is the fact that separates four fleet tokens
    // that otherwise read identically.
    expect(fleetRow).toHaveTextContent("3 machines");
    expect(fleetRow).not.toHaveTextContent("all machines");
    // The chip's title still carries the whole sentence, so the count is checkable on the row.
    const scopeChip = within(fleetRow).getByText("fleet · /mcp/all");
    expect(scopeChip.getAttribute("title")).toContain("Covers 3 machines: workshop, dev-attic");
    expect(scopeChip.getAttribute("title")).toContain("enrolled after");
    // Open the fleet record: every machine is named there, with no `and N more`.
    fireEvent.click(within(fleetRow).getByRole("button", { name: /dsh-fleet/ }));
    const record = document.querySelector(".token-record") as HTMLElement;
    expect(record).not.toBeNull();
    expect(record.textContent).toContain("workshop, dev-attic, dev-a-third-…");
    expect(record.textContent).not.toContain("and 1 more");
    // The open record is a table row too; the two SUMMARY rows are the credentials.
    const summaryRows = [...document.querySelectorAll("tr.token-row")];
    expect(summaryRows).toHaveLength(2);
    expect(summaryRows[0]).toHaveTextContent("dsh-fleet");
    expect(summaryRows[1]).toHaveTextContent("laptop");
  });

  it("states only what differs on a row, and puts everything else behind one disclosure", async () => {
    // **THE MEASURED ROW WAS 156-164 PX AND SAID THE SAME WORDS SEVEN TIMES (the twenty-sixth
    // list, item 3):** `39 tools`, `destructive allowed`, `Expires never`, three machine names and
    // `and 1 more`. A row now carries the two facts that separate one credential from another —
    // how many machines it reaches, and when it was last used — and the rest is its own record.
    const fleet = tokenMeta({
      id: "tok-fleet",
      name: "dsh-fleet",
      device_id: "",
      device_ids: [WORKSHOP.id, ATTIC.id, "dev-a-third-machine"],
      tools: ["files.read", "terminal.write"],
      allow_destructive: true,
      created_at_ms: Date.UTC(2026, 10, 2),
      last_used_ms: Date.UTC(2026, 10, 4, 9, 41, 5)
    });
    mocks.tokens.mockResolvedValue([fleet]);
    draw({ initialSection: "tokens" });

    const row = await screen.findByRole("row", { name: /dsh-fleet/ });
    const face = row.textContent ?? "";
    expect(face).toContain("3 machines");
    expect(face).toContain("used 2026-11-04");
    // The repeated words are not on the row any more.
    expect(face).not.toContain("tools");
    expect(face).not.toContain("destructive");
    expect(face).not.toContain("Expires");
    expect(face).not.toContain("and 1 more");
    expect(row.querySelector("time[datetime]")).not.toBeNull();

    const door = within(row).getByRole("button", { name: /dsh-fleet/ });
    expect(door).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(door);
    expect(door).toHaveAttribute("aria-expanded", "true");
    const record = document.querySelector(".token-record") as HTMLElement;
    expect(record.textContent).toContain("destructive allowed");
    expect(record.textContent).toContain("2026-11-02");
  });

  it("marks the token list as the container the narrow rule stacks", async () => {
    // The sheet is 600 px wide even at 1280, so the token table is measured against its scroller,
    // not the viewport. At <=639 px of that width the row becomes a card: name, scope and tools on
    // top, the actions on their own line under the name. The container is the anchor the CSS
    // queries, and the actions keep the class the rule targets.
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    draw({ initialSection: "tokens" });

    const row = (await screen.findByRole("row", { name: /laptop/ })) as HTMLTableRowElement;
    const scroller = row.closest(".token-table-scroll");
    expect(scroller).not.toBeNull();
    expect(scroller).toHaveClass("table-scroll");
    const nameCell = row.cells[0];
    expect(nameCell.querySelector(".token-name")).not.toBeNull();
    const actions = row.querySelector("td.token-actions");
    expect(actions).not.toBeNull();
    expect(actions).toBe(row.cells[row.cells.length - 1]);
    expect(within(actions as HTMLElement).getByRole("button", { name: "Rotate" })).toBeInTheDocument();
    expect(within(actions as HTMLElement).getByRole("button", { name: "Revoke" })).toBeInTheDocument();
  });

  it("shows a token minted for another machine under that machine's name", async () => {
    mocks.tokens.mockResolvedValue([
      tokenMeta({ id: "tok-attic", name: "attic-ops", device_id: ATTIC.id })
    ]);

    draw({ initialSection: "tokens", devices: [WORKSHOP, ATTIC] });

    const row = await screen.findByRole("row", { name: /attic-ops/ });
    expect(row).toHaveTextContent("attic");
    expect(row).not.toHaveTextContent("this machine");
    // The registry is not empty, so the "none has been minted" sentence would be a lie.
    expect(screen.queryByText(/none has been created yet/)).not.toBeInTheDocument();
  });

  it("lists every registry token when no machine is selected", async () => {
    mocks.tokens.mockResolvedValue([
      tokenMeta({ id: "tok-workshop", name: "workshop-token" }),
      tokenMeta({
        id: "tok-attic",
        name: "attic-token",
        device_id: ATTIC.id,
        created_at_ms: Date.UTC(2026, 10, 3)
      })
    ]);

    draw({ device: null, devices: [WORKSHOP, ATTIC], initialSection: "tokens" });

    expect(await screen.findByRole("row", { name: /workshop-token/ })).toBeInTheDocument();
    expect(screen.getByRole("row", { name: /attic-token/ })).toBeInTheDocument();
    expect(within(screen.getByRole("table")).getAllByRole("row")).toHaveLength(3);
    expect(screen.queryByText(/none has been created yet/)).not.toBeInTheDocument();
  });

  it("mints against all machines with the fleet payload and shows the new row with that scope", async () => {
    mocks.createToken.mockResolvedValue({
      ...CREATED,
      id: "tok-fleet",
      name: "fleet",
      device_id: "",
      device_ids: [WORKSHOP.id, ATTIC.id],
      token: "srm_" + "c".repeat(64)
    });
    draw({ initialSection: "tokens", devices: [WORKSHOP, ATTIC] });

    fireEvent.click(within(tokenForm()).getByRole("button", { name: "all machines" }));
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), { target: { value: "fleet" } });
    fireEvent.click(screen.getByRole("button", { name: "Create token" }));

    await waitFor(() =>
      expect(mocks.createToken).toHaveBeenCalledWith({
        name: "fleet",
        device_ids: [WORKSHOP.id, ATTIC.id],
        tools: ["files.read", "terminal.write"],
        allow_destructive: true
      })
    );
    const row = await screen.findByRole("row", { name: /fleet/ });
    // The count is the row's fact; the names are in the record (backlog item 3).
    expect(row).toHaveTextContent("2 machines");
    // The one-time value is still the reveal; the row is metadata and never the secret.
    expect(screen.getByText("srm_" + "c".repeat(64))).toBeInTheDocument();
    expect(row).not.toHaveTextContent("srm_");
  });

  it("revokes a fleet row through the token endpoint after naming the consequence", async () => {
    mocks.tokens.mockResolvedValue([
      tokenMeta({
        id: "tok-fleet",
        name: "dsh-fleet",
        device_id: "",
        device_ids: [WORKSHOP.id, ATTIC.id]
      })
    ]);
    mocks.revokeToken.mockResolvedValue(undefined);
    draw({ initialSection: "tokens" });

    const row = await screen.findByRole("row", { name: /dsh-fleet/ });
    fireEvent.click(within(row).getByRole("button", { name: "Revoke" }));
    const dialog = await screen.findByRole("dialog", { name: 'Revoke "dsh-fleet"?' });
    expect(within(dialog).getByText(/cannot be recovered/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Revoke token" }));

    await waitFor(() => expect(mocks.revokeToken).toHaveBeenCalledWith("tok-fleet"));
    expect(mocks.revokeToken).toHaveBeenCalledTimes(1);
  });

  it("says what a token is for only when the registry truly has none, and keeps the mint form visible", async () => {
    draw({ initialSection: "tokens" });

    expect(await screen.findByText(/none has been created yet/)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Create a token" })).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("opens on the token a record named, scrolled to its row", async () => {
    mocks.tokens.mockResolvedValue([
      tokenMeta({ id: "tok-first", name: "first" }),
      tokenMeta({ id: "tok-wanted", name: "wanted", created_at_ms: Date.UTC(2026, 10, 2) })
    ]);
    const scrollIntoView = vi.fn();
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = scrollIntoView;

    try {
      draw({ initialSection: "tokens", focusTokenId: "tok-wanted" });

      // The refused token's record opens with it (its reach is the answer to the refusal), so the
      // name matches two rows: the summary row is the one that is marked and carries the disclosure.
      const rows = await screen.findAllByRole("row", { name: /wanted/ });
      expect(rows.length).toBeGreaterThan(0);
      const row = rows.find((candidate) => candidate.classList.contains("is-managed"))!;
      expect(row).toHaveClass("is-managed");
      expect(within(row).getByRole("button", { name: /wanted/ })).toHaveAttribute(
        "aria-expanded",
        "true"
      );
      // `findByRole` waits for the row's render, not for the effect that scrolls to it: the effect
      // runs in a later tick, so asserting the call here raced it (a flake under parallel load).
      await waitFor(() => expect(scrollIntoView).toHaveBeenCalled());
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
    }
  });

  it("defaults the mint scope to this machine and can be switched before minting", async () => {
    mocks.createToken.mockResolvedValue({ ...CREATED, name: "here" });
    draw({ initialSection: "tokens", devices: [WORKSHOP, ATTIC] });

    expect(within(tokenForm()).getByRole("button", { name: "this machine" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    fireEvent.click(within(tokenForm()).getByRole("button", { name: "all machines" }));
    expect(within(tokenForm()).getByRole("button", { name: "all machines" })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), { target: { value: "here" } });
    fireEvent.click(screen.getByRole("button", { name: "Create token" }));

    await waitFor(() =>
      expect(mocks.createToken).toHaveBeenCalledWith(
        expect.objectContaining({ device_ids: [WORKSHOP.id, ATTIC.id] })
      )
    );
  });

  it("states the fixed machine scope and says a different scope needs a new token", () => {
    draw({ initialSection: "tokens" });

    expect(
      screen.getByText(
        "A token's machine scope is fixed when it is created. Rotate keeps it; to cover different machines, create a new token."
      )
    ).toBeInTheDocument();
  });

  it("names the machine the mint form will cover", () => {
    draw({ initialSection: "tokens" });

    expect(
      within(tokenForm()).getByText("This token will cover workshop.")
    ).toBeInTheDocument();
  });

  it("names every machine a fleet mint will cover, as the form opens on the fleet", () => {
    draw({ initialSection: "tokens", device: null, devices: [WORKSHOP, ATTIC] });

    expect(
      within(tokenForm()).getByText(
        "This token will cover the 2 machines enrolled now: workshop (online), attic (online)."
      )
    ).toBeInTheDocument();
  });

  it("marks an offline machine in the coverage sentence with its silence, and still covers it", async () => {
    // The measured bug: a machine 23 hours silent was listed exactly like the live ones. The age is
    // the fleet row's own evidence and formatter, and the clock is pinned so the sentence is exact.
    const now = Date.UTC(2026, 10, 6, 12, 0, 0);
    const clock = vi.spyOn(Date, "now").mockReturnValue(now);
    const asleep: Device = {
      id: "dev-attic",
      name: "attic",
      online: false,
      version: "0.3.42",
      // The measured DESKTOP-14RJCR8 shape: no frame, the silence ages from the newest open close.
      last_seen_ms: now - 2 * 3_600_000,
      last_left_ms: now - (1 * 60 + 49) * 60_000
    };
    const unseen: Device = {
      id: "dev-basement",
      name: "basement",
      online: false,
      version: "0.3.42",
      last_seen_ms: null
    };

    draw({ initialSection: "tokens", device: null, devices: [WORKSHOP, asleep, unseen] });

    expect(
      within(tokenForm()).getByText(
        "This token will cover the 3 machines enrolled now: workshop (online), " +
          "attic (offline, last seen 1h 49m ago), basement (offline)."
      )
    ).toBeInTheDocument();

    // THE STATE IS A STATEMENT, NOT A FILTER: the two offline machines are still in the minted
    // scope. The pinned clock is released before the async mint so `waitFor` reads real time.
    clock.mockRestore();
    fireEvent.change(within(tokenForm()).getByLabelText("Name"), { target: { value: "all" } });
    fireEvent.click(within(tokenForm()).getByRole("button", { name: "Create token" }));
    await waitFor(() =>
      expect(mocks.createToken).toHaveBeenCalledWith(
        expect.objectContaining({ device_ids: [WORKSHOP.id, asleep.id, unseen.id] })
      )
    );
  });
});

describe("ConnectSheet's token dates", () => {
  // Local instants, so the assertions do not depend on the machine's timezone.
  const CREATED_AT = new Date(2026, 10, 2, 17, 3, 9).getTime();
  const USED_AT = new Date(2026, 10, 4, 9, 41, 5).getTime();
  const EXPIRES_AT = new Date(2026, 11, 4, 9, 41, 5).getTime();

  it("dates created, used and expires in ISO, with the exact moment in the title", async () => {
    // The measured token sheet read `used 11/6/2026` / `created 11/4/2026` in en-US: the browser's
    // locale chose the order. The audit's absolute dates are ISO, and so are these.
    mocks.tokens.mockResolvedValue([
      tokenMeta({
        name: "dated",
        created_at_ms: CREATED_AT,
        last_used_ms: USED_AT,
        expires_at_ms: EXPIRES_AT
      })
    ]);

    draw({ initialSection: "tokens" });
    const row = await screen.findByRole("row", { name: /dated/ });
    // **THE DATES ARE THE RECORD'S NOW (the twenty-sixth list, item 3).** A row states what
    // differs between credentials; the exact dates are details, one press away. The record is a
    // <dl>, so each value is found by its own <dt>.
    fireEvent.click(within(row).getByRole("button", { name: /dated/ }));
    const record = document.querySelector(".token-record") as HTMLElement;
    const field = (label: string) => {
      const dt = [...record.querySelectorAll("dt")].find((node) => node.textContent === label)!;
      return dt.nextElementSibling as HTMLElement;
    };
    const created = field("Created").querySelector("time") as HTMLTimeElement;
    const expires = field("Expires").querySelector("time") as HTMLTimeElement;

    expect(created).toHaveTextContent(/^2026-11-02$/);
    expect(expires).toHaveTextContent(/^2026-12-04$/);
    // The exact time is the cell's title, with the audit's UTC instant beside it.
    expect(created).toHaveAttribute(
      "title",
      `2026-11-02 17:03:09 (${new Date(CREATED_AT).toISOString()})`
    );
    expect(expires.getAttribute("title")).toContain("09:41:05");
    // The row's own facts line states when it was last used, and it is a <Moment> too.
    const factsUsed = row.querySelector(".token-facts time") as HTMLTimeElement;
    expect(factsUsed).toHaveTextContent(/^2026-11-04$/);
    expect(factsUsed.getAttribute("title")).toContain("09:41:05");
    expect(created).toHaveAttribute("dateTime", new Date(CREATED_AT).toISOString());
    // Not one locale's slash form anywhere on the row.
    expect(row.textContent).not.toMatch(/\d{1,2}\/\d{1,2}\/\d{4}/);
  });

  it("keeps never for a token with no expiry and never used for one no call has used", async () => {
    mocks.tokens.mockResolvedValue([
      tokenMeta({ name: "unused", created_at_ms: CREATED_AT })
    ]);

    draw({ initialSection: "tokens" });
    const row = await screen.findByRole("row", { name: /unused/ });
    // The summary says `never used` without an element that pretends to be a date…
    const facts = row.querySelector(".token-facts") as HTMLElement;
    expect(facts).toHaveTextContent("never used");
    expect(facts.querySelector("time")).toBeNull();
    // …and the record states both absences as words, with no <time> for either.
    fireEvent.click(within(row).getByRole("button", { name: /unused/ }));
    const record = document.querySelector(".token-record") as HTMLElement;
    const field = (label: string) => {
      const dt = [...record.querySelectorAll("dt")].find((node) => node.textContent === label)!;
      return dt.nextElementSibling as HTMLElement;
    };
    expect(field("Expires")).toHaveTextContent("never");
    expect(field("Expires").querySelector("time")).toBeNull();
    expect(field("Last used")).toHaveTextContent("never");
    expect(field("Last used").querySelector("time")).toBeNull();
  });
});
