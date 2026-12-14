import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { type Created, type Device, type TokenMeta } from "./api";
import { AccessPage } from "./AccessPage";
import { exactMoment } from "./format";

const mocks = vi.hoisted(() => ({
  tokens: vi.fn(),
  createToken: vi.fn(),
  rotateToken: vi.fn(),
  revokeToken: vi.fn()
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

const WORKSHOP: Device = {
  id: "dev-workshop",
  name: "workshop",
  online: true,
  version: "0.3.42",
  last_seen_ms: 1
};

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
  mocks.tokens.mockResolvedValue([]);
  mocks.createToken.mockReset();
  mocks.rotateToken.mockReset();
  mocks.revokeToken.mockReset();
});

function draw(overrides: Record<string, unknown> = {}) {
  const onConnect = vi.fn();
  const view = render(
    <AccessPage device={WORKSHOP} devices={[WORKSHOP]} onConnect={onConnect} {...overrides} />
  );
  return { ...view, onConnect };
}

describe("Access page", () => {
  it("uses section headings beneath the Access page heading", async () => {
    draw();
    expect(screen.getByRole("heading", { name: "Access", level: 1 })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Clients and tokens", level: 2 })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Connect a client" })).toBeInTheDocument();
    expect(await screen.findByText(/none has been created yet/)).toBeInTheDocument();
  });

  it("keeps the credential registry on the page without a dialog or body lock", () => {
    const previousOverflow = document.body.style.overflow;
    draw();
    expect(screen.getByRole("region", { name: "Clients and tokens" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(document.body.style.overflow).toBe(previousOverflow);
    // The one verb on the page is the door to the sheet, and it is a page action, not a tab.
    expect(screen.getByRole("button", { name: "Connect a client" })).toBeInTheDocument();
    expect(screen.queryByRole("tablist", { name: "Connect sections" })).not.toBeInTheDocument();
  });

  it("keeps revoke cancel-first and restores the page action's focus", async () => {
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    const previousOverflow = document.body.style.overflow;
    draw();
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

describe("Access confirmations", () => {
  it.each(["Rotate", "Revoke"])("cancels %s with Escape or Cancel and returns to the token action", async (action) => {
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    draw();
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

  it("keeps a busy revoke confirmation open until the answer arrives", async () => {
    let finish!: () => void;
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    mocks.revokeToken.mockReturnValue(new Promise<void>((resolve) => { finish = resolve; }));
    draw();
    fireEvent.click(await screen.findByRole("button", { name: "Revoke" }));
    const dialog = screen.getByRole("dialog", { name: 'Revoke "laptop"?' });
    fireEvent.click(within(dialog).getByRole("button", { name: "Revoke token" }));
    expect(within(dialog).getByRole("button", { name: "Revoking…" })).toBeDisabled();
    expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeDisabled();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(dialog).toBeInTheDocument();
    expect(mocks.revokeToken).toHaveBeenCalledTimes(1);
    await act(async () => finish());
    expect(screen.queryByRole("dialog", { name: 'Revoke "laptop"?' })).not.toBeInTheDocument();
  });
});

describe("Access rotates and revokes", () => {
  it("rotates a token after naming the cost, then shows the new value once", async () => {
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    mocks.rotateToken.mockResolvedValue({ ...CREATED, token: "srm_" + "b".repeat(64) });
    draw();

    fireEvent.click(await screen.findByRole("button", { name: "Rotate" }));
    const dialog = await screen.findByRole("dialog", { name: 'Rotate "laptop"?' });
    expect(within(dialog).getByText(/stops working/)).toBeInTheDocument();
    expect(within(dialog).getByText(/shown once/)).toBeInTheDocument();
    expect(within(dialog).getByText(/keeps this token's name, machine scope/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Rotate token" }));

    await waitFor(() => expect(mocks.rotateToken).toHaveBeenCalledWith("tok-device"));
    expect(await screen.findByText("Copy this token now. It is not shown again.")).toBeInTheDocument();
    expect(screen.getByText("srm_" + "b".repeat(64))).toBeInTheDocument();
  });

  it("names the expiry policy the server applies before a rotate", async () => {
    mocks.tokens.mockResolvedValue([
      tokenMeta({ expires_at_ms: new Date(2026, 11, 4, 9, 41, 5).getTime() })
    ]);
    draw();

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
    const oldExpiry = new Date(2026, 11, 4, 9, 41, 5).getTime();
    const newExpiry = new Date(2026, 11, 7, 4, 56, 21).getTime();
    mocks.tokens.mockResolvedValue([tokenMeta({ expires_at_ms: oldExpiry })]);
    mocks.rotateToken.mockResolvedValue({
      ...CREATED,
      created_at_ms: newExpiry - 30 * 86400_000,
      expires_at_ms: newExpiry,
      token: "srm_" + "b".repeat(64)
    });
    draw();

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
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    mocks.revokeToken.mockResolvedValue(undefined);
    draw();

    fireEvent.click(await screen.findByRole("button", { name: "Revoke" }));
    const dialog = await screen.findByRole("dialog", { name: 'Revoke "laptop"?' });
    expect(within(dialog).getByText(/cannot be recovered/)).toBeInTheDocument();
    expect(mocks.revokeToken).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Revoke token" }));

    await waitFor(() => expect(mocks.revokeToken).toHaveBeenCalledWith("tok-device"));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: 'Revoke "laptop"?' })).not.toBeInTheDocument());
  });
});

describe("Access's one credential list", () => {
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

    draw();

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
    draw();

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
    // The token table is measured against its scroller, not the viewport. At <=639 px of that
    // width the row becomes a card: name, scope and tools on top, the actions on their own line
    // under the name. The container is the anchor the CSS queries, and the actions keep the class
    // the rule targets.
    mocks.tokens.mockResolvedValue([tokenMeta()]);
    draw();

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

    draw({ devices: [WORKSHOP, ATTIC] });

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

    draw({ device: null, devices: [WORKSHOP, ATTIC] });

    expect(await screen.findByRole("row", { name: /workshop-token/ })).toBeInTheDocument();
    expect(screen.getByRole("row", { name: /attic-token/ })).toBeInTheDocument();
    expect(within(screen.getByRole("table")).getAllByRole("row")).toHaveLength(3);
    expect(screen.queryByText(/none has been created yet/)).not.toBeInTheDocument();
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
    draw();

    const row = await screen.findByRole("row", { name: /dsh-fleet/ });
    fireEvent.click(within(row).getByRole("button", { name: "Revoke" }));
    const dialog = await screen.findByRole("dialog", { name: 'Revoke "dsh-fleet"?' });
    expect(within(dialog).getByText(/cannot be recovered/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "Revoke token" }));

    await waitFor(() => expect(mocks.revokeToken).toHaveBeenCalledWith("tok-fleet"));
    expect(mocks.revokeToken).toHaveBeenCalledTimes(1);
  });

  it("says what a token is for only when the registry truly has none", async () => {
    draw();

    expect(await screen.findByText(/none has been created yet/)).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Create a token" })).not.toBeInTheDocument();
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
      draw({ focusTokenId: "tok-wanted" });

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
});

describe("Access's token dates", () => {
  // Local instants, so the assertions do not depend on the machine's timezone.
  const CREATED_AT = new Date(2026, 10, 2, 17, 3, 9).getTime();
  const USED_AT = new Date(2026, 10, 4, 9, 41, 5).getTime();
  const EXPIRES_AT = new Date(2026, 11, 4, 9, 41, 5).getTime();

  it("dates created, used and expires in ISO, with the exact moment in the title", async () => {
    mocks.tokens.mockResolvedValue([
      tokenMeta({
        name: "dated",
        created_at_ms: CREATED_AT,
        last_used_ms: USED_AT,
        expires_at_ms: EXPIRES_AT
      })
    ]);

    draw();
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

    draw();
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
