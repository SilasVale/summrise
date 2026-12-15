import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { HttpError, type Created, type Device } from "./api";
import { ConnectSheet } from "./ConnectSheet";
import type { CatalogueTool } from "./useToolCatalogue";

const mocks = vi.hoisted(() => ({
  tokens: vi.fn(),
  createToken: vi.fn(),
  rotateToken: vi.fn(),
  revokeToken: vi.fn()
}));

// The static catalogue's state, as the mocked hook hands it to the form. A test may replace the
// tools (unread `null` flags) or the state (loading / fallback + error) to exercise the wording.
const catalogue = vi.hoisted(() => ({
  tools: [] as CatalogueTool[],
  source: "registry" as "registry" | "fallback",
  loading: false,
  error: null as string | null,
  retry: vi.fn()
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

vi.mock("./useToolCatalogue", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./useToolCatalogue")>();
  // A stable state object: the real hook returns state, and an effect that depends on it must not
  // re-run every render.
  return { ...actual, useToolCatalogue: () => catalogue };
});

const WORKSHOP: Device = {
  id: "dev-workshop",
  name: "workshop",
  online: true,
  version: "0.3.42",
  last_seen_ms: 1
};

function tool(name: string, capability: string, destructive: boolean | null): CatalogueTool {
  return {
    name,
    description: "",
    source: "builtin",
    capability,
    destructive
  };
}

const ATTIC: Device = {
  id: "dev-attic",
  name: "attic",
  online: true,
  version: "0.3.42",
  last_seen_ms: 2
};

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
  catalogue.tools = [tool("files.read", "files", false), tool("terminal.write", "terminal", true)];
  catalogue.source = "registry";
  catalogue.loading = false;
  catalogue.error = null;
  catalogue.retry.mockReset();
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
  const onManageTokens = vi.fn();
  const view = render(
    <ConnectSheet
      device={WORKSHOP}
      devices={[WORKSHOP]}
      initialSection="endpoint"
      onClose={onClose}
      onManageTokens={onManageTokens}
      {...overrides}
    />
  );
  return { ...view, onClose, onManageTokens };
}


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
    if (to === "Clients and tokens") await screen.findByRole("heading", { name: "Create a token" });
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


describe("ConnectSheet", () => {
  it("opens on the credential half by default: the first-connect task wants a credential", () => {
    render(
      <ConnectSheet
        device={WORKSHOP}
        devices={[WORKSHOP]}
        onClose={vi.fn()}
        onManageTokens={vi.fn()}
      />
    );
    expect(screen.getByRole("tab", { name: "Clients and tokens" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    expect(screen.getByRole("heading", { name: "Create a token" })).toBeInTheDocument();
  });

  it("switches between the endpoint, the four clients and the mint form", () => {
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
    expect(screen.getByRole("heading", { name: "Create a token" })).toBeInTheDocument();
    expect(screen.getByText(/2 tools · 1 can change this machine/)).toBeInTheDocument();
    // The registry is Access's, and the sheet says where it went instead of listing it here.
    expect(screen.queryByRole("heading", { name: "Existing tokens" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Manage tokens in Access" })).toBeInTheDocument();
  });

  it("opens on the credential half when an entry asked for clients, under the sheet's one name", () => {
    draw({ initialSection: "clients" });
    expect(screen.getByRole("dialog", { name: "Connect a client" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Clients and tokens" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    expect(screen.getByRole("heading", { name: "Create a token" })).toBeInTheDocument();
  });

  it("creates a token once and forgets it after leaving the sheet", async () => {
    const first = draw();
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
    draw();
    expect(document.body.textContent).not.toContain(CREATED.token);
    expect(screen.queryByText("Copy this token now. It is not shown again.")).not.toBeInTheDocument();
  });

  it("includes the control-plane transaction tools in the default all-tools preset", async () => {
    // A record minted from this form must carry the three verbs that group work, even though the
    // device's answer predates them: the default preset is the whole catalogue, and the catalogue
    // the form falls back to includes the control plane.
    catalogue.tools = [
      tool("files.read", "files", false),
      tool("txn.begin", "txn", false),
      tool("txn.commit", "txn", false),
      tool("txn.abort", "txn", false)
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
    catalogue.tools = [tool("files.read", "files", null), tool("terminal.write", "terminal", null)];
    draw({ device: null, devices: [WORKSHOP], initialSection: "tokens" });

    const count = within(tokenForm()).getByText(/2 tools/);
    expect(count).toHaveTextContent(
      "2 tools (console registry) · the count of tools that can change a machine is read from the console registry"
    );
    // The measured bug: the fallback's unread flags were printed as a fact of zero.
    expect(count.textContent).not.toContain("0 can change");
    expect(count.textContent).not.toContain("read from a machine");
  });

  it("dims the endpoint and disables Copy while the machine is offline", () => {
    draw({ device: { ...WORKSHOP, online: false } });
    const copy = screen.getByRole("button", { name: "Copy" });
    expect(copy).toBeDisabled();
    expect(screen.getByText(`http://localhost:3000/mcp/${WORKSHOP.id}`)).toHaveClass("dim");
  });

  it("counts an offline machine from the served static catalogue and still covers it", () => {
    // D1/O21: the catalogue is the console's registry, not the machine's live `tools/list`, so an
    // offline machine no longer needs a fallback note or a Retry. It stays covered and marked.
    const now = Date.UTC(2026, 10, 6, 12, 0, 0);
    const clock = vi.spyOn(Date, "now").mockReturnValue(now);
    const asleep: Device = {
      ...WORKSHOP,
      online: false,
      last_seen_ms: now - 2 * 3_600_000
    };

    try {
      draw({ device: asleep, devices: [asleep], initialSection: "tokens" });

      expect(
        within(tokenForm()).getByText("2 tools · 1 can change this machine")
      ).toBeInTheDocument();
      expect(
        within(tokenForm()).getByText(
          "This token will cover workshop (offline, last seen 2h ago)."
        )
      ).toBeInTheDocument();
      expect(within(tokenForm()).queryByRole("button", { name: "Retry" })).toBeNull();
      expect(within(tokenForm()).queryByText(/static fallback|last tool list|live list/i)).toBeNull();

      // The count is about the catalogue, not the grid: every preset keeps stating it.
      fireEvent.click(within(tokenForm()).getByRole("button", { name: "Non-destructive" }));
      expect(within(tokenForm()).getByText("1 tool · 0 can change this machine")).toBeInTheDocument();
      for (const preset of ["Choose tools…", "All tools"]) {
        fireEvent.click(within(tokenForm()).getByRole("button", { name: preset }));
        expect(within(tokenForm()).getByText("2 tools · 1 can change this machine")).toBeInTheDocument();
      }
    } finally {
      clock.mockRestore();
    }
  });

  it("labels the fallback catalogue as the console registry's and offers no Retry", () => {
    catalogue.tools = [tool("files.read", "files", null), tool("terminal.write", "terminal", null)];
    catalogue.source = "fallback";
    catalogue.error = "the console registry could not be read";
    draw({ initialSection: "tokens" });

    expect(
      within(tokenForm()).getByText(
        "2 tools (console registry; the registry could not be read) · " +
          "the count of tools that can change a machine is read from the console registry"
      )
    ).toBeInTheDocument();
    expect(within(tokenForm()).getByText("This token will cover workshop.")).toBeInTheDocument();
    // The form does not own a second read or a Retry, and never calls the fallback a live list.
    expect(within(tokenForm()).queryByRole("button", { name: "Retry" })).toBeNull();
    expect(
      within(tokenForm()).queryByText(/static fallback|last tool list|live list|live catalogue/i)
    ).toBeNull();
    // The unread flags cannot be offered as "Non-destructive".
    expect(within(tokenForm()).getByRole("button", { name: "Non-destructive" })).toBeDisabled();
  });

  it("says the registry is reading, with no zero count and no Retry", () => {
    catalogue.tools = [];
    catalogue.loading = true;
    catalogue.source = "fallback";
    draw({ initialSection: "tokens" });

    expect(within(tokenForm()).getByText("Reading the console's tool registry…")).toBeInTheDocument();
    expect(within(tokenForm()).queryByText(/0 tools/)).toBeNull();
    expect(within(tokenForm()).queryByRole("button", { name: "Retry" })).toBeNull();
    expect(within(tokenForm()).queryByText(/live list|static fallback/i)).toBeNull();
  });

  it("names the console registry when a served catalogue's flags were partly unread", () => {
    catalogue.tools = [tool("files.read", "files", false), tool("terminal.write", "terminal", null)];
    draw({ initialSection: "tokens" });

    const count = within(tokenForm()).getByText(/2 tools/);
    expect(count).toHaveTextContent(
      "2 tools (console registry) · the count of tools that can change a machine is read from the console registry"
    );
    expect(count).not.toHaveTextContent(/0 can change|read from a machine/);
    expect(within(tokenForm()).queryByRole("button", { name: "Retry" })).toBeNull();
    expect(within(tokenForm()).queryByText(/last tool list|live list/i)).toBeNull();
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

describe("ConnectSheet's mint form", () => {
  it("mints against all machines with the fleet payload and shows the fleet configuration", async () => {
    mocks.createToken.mockResolvedValue({
      ...CREATED,
      id: "tok-fleet",
      name: "fleet",
      device_id: "",
      device_ids: [WORKSHOP.id, ATTIC.id],
      token: "srm_" + "c".repeat(64)
    });
    draw({ initialSection: "clients", devices: [WORKSHOP, ATTIC] });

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
    // The one-time value is the reveal, and the fleet result points at /mcp/all.
    expect(await screen.findByText("srm_" + "c".repeat(64))).toBeInTheDocument();
    expect(document.querySelector(".created-token")?.textContent).toContain("/mcp/all");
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
