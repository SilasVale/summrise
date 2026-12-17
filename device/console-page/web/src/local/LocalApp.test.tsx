import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Session } from "../api";
import { resetLocalDoorForTest } from "../localDoor";
import { resetPageTxnForTest } from "../terminalTxn";
import { CACHED_GROUP_KEY, ONBOARDED_KEY, REMEMBERED_ROUTE_KEY } from "../localRoutes";
import { LocalApp, resetLocalPageForTest } from "./LocalApp";

const SESSION: Session = {
  authenticated: true,
  via: "local",
  scope: "local",
  device_id: "dev-this-0001",
  name: "workshop",
  version: "2.2.0"
};

const GROUP_DOC = {
  joined: true,
  group: {
    id: "grp-home-0001",
    name: "home",
    host: "100.64.0.9:7738",
    role: "admin",
    this_device_id: "dev-this-0001",
    members: [
      { id: "dev-this-0001", name: "workshop", online: true, role: "admin", last_seen_ms: Date.now() - 4_000 },
      { id: "dev-attic-0002", name: "attic", online: false, role: "member", last_seen_ms: Date.now() - 620_000 }
    ],
    mcp: { local: "http://127.0.0.1:7777/mcp", group: "http://100.64.0.9:7738/mcp/all" }
  }
};

function reply(status: number, body: unknown, statusText = ""): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText,
    text: async () => (typeof body === "string" ? body : JSON.stringify(body)),
    json: async () => body
  } as unknown as Response;
}

function localMcpReply(body: { id?: number; method?: string; params?: { name?: string } }): Response {
  if (body.method === "tools/list") {
    return reply(200, {
      jsonrpc: "2.0",
      id: body.id ?? 1,
      result: {
        tools: [
          { name: "files.list", description: "List files", annotations: { readOnlyHint: true } },
          { name: "runs.exec", annotations: { destructiveHint: true } },
          { name: "system.process_list", annotations: { readOnlyHint: true } }
        ]
      }
    });
  }
  const name = body.params?.name;
  let text = "{}";
  if (name === "txn.begin") text = JSON.stringify({ txn: "txn-local-1" });
  if (name === "terminal.list") text = "[]";
  if (name === "files.list") text = JSON.stringify({ entries: [] });
  if (name === "runs.list") text = "[]";
  if (name === "system.process_list") text = "[]";
  return reply(200, {
    jsonrpc: "2.0",
    id: body.id ?? 1,
    result: { content: [{ type: "text", text }] }
  });
}

type Mode = "local" | "joined" | "unreachable";

function makeServer(initial: Mode = "local", role: "admin" | "member" = "admin") {
  let mode: Mode = initial;
  const urls: string[] = [];
  const fetchMock = vi.fn(async (input: string | URL | Request, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    urls.push(url);
    if (url === "/api/group/status") {
      if (mode === "joined") {
        return reply(200, {
          ...GROUP_DOC,
          group: {
            ...GROUP_DOC.group,
            role,
            members: GROUP_DOC.group.members.map((member) => (member.id === "dev-this-0001" ? { ...member, role } : member))
          }
        });
      }
      if (mode === "unreachable") return reply(503, { message: "group host is down" }, "Service Unavailable");
      return reply(404, { message: "no group service on this machine" }, "Not Found");
    }
    if (url.startsWith("/api/group/fleet")) {
      return reply(200, {
        machines: [
          { id: "dev-this-0001", name: "workshop", online: true, version: "2.2.0", role: "admin" },
          { id: "dev-attic-0002", name: "attic", online: false, version: "2.2.0", role: "member" }
        ]
      });
    }
    if (url.startsWith("/api/group/audit")) {
      return reply(200, {
        lines: [
          {
            ts_ms: Date.now() - 30_000,
            kind: "mcp",
            device_id: "dev-attic-0002",
            tool: "files.list",
            status: 200,
            sentence: "Listed /srv for the group",
            caller: "client"
          }
        ]
      });
    }
    if (url.startsWith("/api/group/tokens")) {
      return reply(200, {
        tokens: [
          {
            id: "tok-fleet-0001",
            name: "laptop-dsh",
            kind: "fleet",
            device_ids: ["dev-attic-0002"],
            allow_destructive: false,
            created_at_ms: Date.now() - 86_400_000,
            last_used_ms: Date.now() - 120_000
          }
        ]
      });
    }
    if (url.startsWith("/api/group/epoch")) {
      return reply(200, { epoch: 3, state: "ready", custody: "host", updated_at_ms: Date.now() - 3_600_000 });
    }
    if (url.startsWith("/api/group/")) return reply(404, { message: "no group service on this machine" }, "Not Found");
    if (url === "/api/local/mcp") {
      return localMcpReply(JSON.parse(String(init?.body ?? "{}")) as { id?: number; method?: string; params?: { name?: string } });
    }
    if (url === "/api/group/mcp") {
      return reply(200, { result: { content: [{ type: "text", text: "{}" }] } });
    }
    if (url === "/api/panel") {
      return reply(200, {
        version: "2.2.0",
        mcp_endpoint: "http://127.0.0.1:7777/mcp",
        token_file: "/home/op/.summrise/install-token",
        token_command: "cat /home/op/.summrise/install-token",
        data_dir: "/home/op/.summrise"
      });
    }
    if (url.startsWith("/api/panel/ops")) return reply(200, { operations: [], missing_session: false, truncated: false });
    if (url.startsWith("/api/panel/txns")) return reply(200, { txns_working: 0, txns_max: 32, txns: [] });
    if (url.startsWith("/api/panel/")) return reply(200, {});
    return reply(404, { message: `mock: no route for ${url}` }, "Not Found");
  });
  vi.stubGlobal("fetch", fetchMock);
  return {
    fetchMock,
    urls,
    paths: () => urls.map((url) => url.split("?")[0]!),
    setMode: (next: Mode) => {
      mode = next;
    }
  };
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState(null, "", "/");
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  resetLocalPageForTest();
  resetLocalDoorForTest();
  resetPageTxnForTest();
  window.history.replaceState(null, "", "/");
});

describe("the local-first page shell", () => {
  it("shows the three-choice onboarding on first run, with no sign-in and no hub reads", async () => {
    const server = makeServer("local");
    render(<LocalApp session={SESSION} />);

    expect(await screen.findByRole("heading", { name: "This machine is ready", level: 1 })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Use this machine only" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Create a group" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Join a group" })).toBeInTheDocument();
    expect(screen.queryByText(/Sign in/i)).toBeNull();
    expect(screen.queryByLabelText(/operator token/i)).toBeNull();
    expect(screen.queryByRole("navigation", { name: "Fleet" })).toBeNull();

    // Membership and the loopback snapshot are the page's own reads; no hub surface is touched.
    for (const forbidden of ["/fleet", "/tokens", "/audit", "/tools", "/health"]) {
      expect(server.paths().filter((path) => path === forbidden || path.startsWith(`${forbidden}/`)), forbidden).toEqual([]);
    }
    expect(server.paths()).toContain("/api/group/status");
    // The address settles on the first-run landing even before the choice is made.
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/terminal"));
  });

  it("enters the local-only workspace with six Machine tabs, Local only chip, no Fleet and a settled address", async () => {
    const server = makeServer("local");
    render(<LocalApp session={SESSION} />);
    fireEvent.click(await screen.findByRole("button", { name: "Use this machine only" }));

    expect(await screen.findByRole("heading", { name: "This machine", level: 1 })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "This machine is ready" })).toBeNull();
    expect(localStorage.getItem(ONBOARDED_KEY)).toBe("1");
    expect(window.location.hash).toBe("#machine/this/terminal");

    const rail = screen.getByRole("navigation", { name: "Machine" });
    expect(within(rail).getAllByRole("button").map((button) => button.getAttribute("data-lf-tab"))).toEqual([
      "terminal",
      "screen",
      "files",
      "runs",
      "tools",
      "machine"
    ]);
    expect(screen.queryByRole("navigation", { name: "Fleet" })).toBeNull();
    const topbar = document.querySelector<HTMLElement>(".lf-topbar")!;
    expect(within(topbar).getByText("Local")).toBeInTheDocument();
    expect(within(topbar).getByRole("button", { name: /Local only/ })).toBeInTheDocument();
    // One current tab per navigation group: the rail destination and the workspace strip both
    // carry aria-current="page"; there is no data-active fallback.
    const currentIn = (root: HTMLElement) =>
      within(root)
        .getAllByRole("button")
        .filter((button) => button.getAttribute("aria-current") === "page")
        .map((button) => button.textContent);
    expect(currentIn(rail)).toEqual(["Terminal"]);
    const workspaceTabs = screen.getByRole("navigation", { name: "Machine workspace" });
    expect(within(workspaceTabs).getAllByRole("button")).toHaveLength(6);
    expect(currentIn(workspaceTabs)).toEqual(["Terminal"]);
    expect(within(workspaceTabs).getByRole("button", { name: "Terminal" })).toHaveAttribute("aria-current", "page");
    expect(within(workspaceTabs).getByRole("button", { name: "Files" })).not.toHaveAttribute("aria-current");
    expect(document.querySelectorAll('[aria-current="page"]')).toHaveLength(2);

    // The reused Files panel sits under the one h1 with its own h2 heading.
    fireEvent.click(within(workspaceTabs).getByRole("button", { name: "Files" }));
    expect(await screen.findByRole("heading", { name: "Files" })).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/files"));
    expect(currentIn(rail)).toEqual(["Files"]);
    expect(currentIn(workspaceTabs)).toEqual(["Files"]);
    expect(within(workspaceTabs).getByRole("button", { name: "Files" })).toHaveAttribute("aria-current", "page");
    expect(document.querySelectorAll('[aria-current="page"]')).toHaveLength(2);

    // Screen comes from the reused panel and needs no Tool call to show its heading.
    fireEvent.click(within(workspaceTabs).getByRole("button", { name: "Screen" }));
    expect(await screen.findByRole("heading", { name: "Screen" })).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/screen"));

    // Local-only made no Fleet, token, audit or hub tool read, on the whole path.
    for (const forbidden of ["/fleet", "/tokens", "/audit", "/tools"]) {
      expect(server.paths().filter((path) => path === forbidden || path.startsWith(`${forbidden}/`)), forbidden).toEqual([]);
    }
    expect(document.title).toBe("Screen · Summrise");
  });

  it("restores the remembered last page and keeps a deep link instead of rewriting it to #home", async () => {
    const server = makeServer("local");
    localStorage.setItem(ONBOARDED_KEY, "1");
    localStorage.setItem(REMEMBERED_ROUTE_KEY, "#machine/this/files");
    render(<LocalApp session={SESSION} />);

    expect(await screen.findByRole("heading", { name: "Files" })).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/files"));
    expect(window.location.hash).not.toBe("#home");
    expect(server.paths()).not.toContain("/fleet");
    cleanup();

    // A direct deep link wins over the remembered route.
    window.history.replaceState(null, "", "/#machine/this/runs");
    localStorage.setItem(REMEMBERED_ROUTE_KEY, "#machine/this/files");
    render(<LocalApp session={SESSION} />);
    expect(await screen.findByRole("heading", { name: "Run history" })).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/runs"));
  });

  it("makes Skip to content the first Tab stop and moves focus to main without changing the address", async () => {
    makeServer("local");
    const { container } = render(<LocalApp session={SESSION} />);
    await screen.findByRole("heading", { name: "This machine is ready", level: 1 });
    const focusableSelector = "a[href], button, input, select, textarea, summary, [tabindex]:not([tabindex='-1'])";
    const skip = container.querySelector<HTMLAnchorElement>("a.skip-link");
    expect(skip).not.toBeNull();
    expect(skip).toHaveTextContent("Skip to content");
    expect(container.querySelector(focusableSelector)).toBe(skip);
    await waitFor(() => expect(window.location.hash).not.toBe(""));
    const onboardingHash = window.location.hash;
    fireEvent.click(skip!);
    expect(document.activeElement).toBe(container.querySelector("main#main"));
    expect(window.location.hash).toBe(onboardingHash);

    fireEvent.click(screen.getByRole("button", { name: "Use this machine only" }));
    await screen.findByRole("heading", { name: "This machine", level: 1 });
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/terminal"));
    const shellSkip = container.querySelector<HTMLAnchorElement>("a.skip-link");
    expect(shellSkip).not.toBeNull();
    expect(container.querySelector(focusableSelector)).toBe(shellSkip);
    fireEvent.click(shellSkip!);
    expect(document.activeElement).toBe(container.querySelector("main#main"));
    expect(window.location.hash).toBe("#machine/this/terminal");
  });

  it("closes the avatar disclosure on Escape, restores focus and reports aria-expanded", async () => {
    makeServer("local");
    localStorage.setItem(ONBOARDED_KEY, "1");
    render(<LocalApp session={SESSION} />);
    await screen.findByRole("heading", { name: "This machine", level: 1 });
    const summary = screen.getByLabelText("Account menu");
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(summary.closest("details")).not.toHaveAttribute("open");

    fireEvent.click(summary);
    expect(summary).toHaveAttribute("aria-expanded", "true");
    expect(summary.closest("details")).toHaveAttribute("open");
    const item = screen.getByRole("button", { name: "MCP access" });
    item.focus();
    fireEvent.keyDown(item, { key: "Escape" });
    expect(summary).toHaveAttribute("aria-expanded", "false");
    expect(summary.closest("details")).not.toHaveAttribute("open");
    expect(document.activeElement).toBe(summary);
  });

  it("draws local-only Machine facts without the retired console or fleet-read copy", async () => {
    makeServer("local");
    localStorage.setItem(ONBOARDED_KEY, "1");
    localStorage.setItem(REMEMBERED_ROUTE_KEY, "#machine/this/machine");
    render(<LocalApp session={SESSION} />);
    expect(await screen.findByRole("heading", { name: "Machine operations", level: 2 })).toBeInTheDocument();
    const main = document.querySelector("main#main")!;
    expect(main.textContent).not.toMatch(/console/i);
    expect(main.textContent).not.toMatch(/fleet read/i);
    expect(main.textContent).toMatch(/This page has not read this machine's facts yet/);
    expect(main.textContent).toMatch(/Read the machine now/);
  });
});

describe("joined group", () => {
  it("shows Fleet, group facts and the group panel, and Access carries the MCP client card", async () => {
    const server = makeServer("joined");
    localStorage.setItem(ONBOARDED_KEY, "1");
    render(<LocalApp session={SESSION} />);

    expect(await screen.findByRole("heading", { name: "workshop", level: 1 })).toBeInTheDocument();
    const rail = screen.getByRole("navigation", { name: "Machine" });
    const fleetNav = await screen.findByRole("navigation", { name: "Fleet" });
    expect(within(fleetNav).getAllByRole("button").map((button) => button.getAttribute("data-lf-fleet"))).toEqual([
      "overview",
      "machines",
      "activity",
      "access"
    ]);
    expect(within(rail).getAllByRole("button")).toHaveLength(6);
    expect(screen.getByRole("button", { name: /Group: home/ })).toBeInTheDocument();
    expect(screen.getByText("Online")).toBeInTheDocument();
    expect(document.querySelector('[data-lf-rail-footer="true"]')?.textContent).toMatch(/Group: home/);
    expect(document.querySelector('[data-lf-rail-footer="true"]')?.textContent).toMatch(/100\.64\.0\.9:7738/);
    expect(document.querySelector('[data-lf-rail-footer="true"]')?.textContent).toMatch(/Admin · 2 machines/);
    await waitFor(() => expect(server.paths()).toContain("/api/group/fleet"));
    expect(server.paths()).toContain("/api/group/audit");

    // Group chip opens the panel overlay with facts, members, both endpoints and admin actions.
    fireEvent.click(screen.getByRole("button", { name: /Group: home/ }));
    const dialog = await screen.findByRole("dialog", { name: 'Group "home"' });
    // The panel opens on its neutral Close, never on the first action.
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Close" })));
    expect(dialog.querySelector('[data-lf-group-id="true"]')?.textContent).toContain("grp-home-0001");
    expect(dialog.querySelector('[data-lf-group-host="true"]')?.textContent).toContain("100.64.0.9:7738");
    expect(dialog.querySelector('[data-lf-group-role="true"]')?.textContent).toMatch(/Admin/);
    expect(dialog.querySelectorAll('[data-lf-member-list="true"] li')).toHaveLength(2);
    expect(within(dialog).getByText("this machine")).toBeInTheDocument();
    expect(dialog.querySelector('[data-lf-mcp-local="true"]')?.textContent).toBe("http://127.0.0.1:7777/mcp");
    expect(dialog.querySelector('[data-lf-mcp-group="true"]')?.textContent).toBe("http://100.64.0.9:7738/mcp/all");
    for (const label of ["Add machine", "Admin pairing", "Rename group", "Leave group"]) {
      expect(within(dialog).getByRole("button", { name: label }), label).toBeEnabled();
    }
    // Offline last-seen is a duration ("10m ago"), never raw epoch milliseconds.
    expect(dialog.textContent).toMatch(/last seen \d+[smhd](?: \d+[smhd])? ago/);
    expect(dialog.textContent).not.toMatch(/\d{5,}[smhd] ago/);
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Fleet Access reads tokens + epoch and draws both MCP endpoints and the client config card.
    fireEvent.click(within(fleetNav).getByRole("button", { name: "Access" }));
    expect(await screen.findByRole("heading", { name: "Access", level: 1 })).toBeInTheDocument();
    await waitFor(() => expect(server.paths()).toContain("/api/group/tokens"));
    expect(server.paths()).toContain("/api/group/epoch");
    expect(await screen.findByRole("heading", { name: "MCP clients", level: 3 })).toBeInTheDocument();
    const mcpCard = document.querySelector('[data-lf-mcp-section="access"]');
    expect(mcpCard).not.toBeNull();
    expect(mcpCard!.textContent).toContain("http://127.0.0.1:7777/mcp");
    expect(mcpCard!.textContent).toContain("http://100.64.0.9:7738/mcp/all");
    expect(await screen.findByText("laptop-dsh")).toBeInTheDocument();
    expect(mcpCard!.textContent).toMatch(/claude|codex|dsh/i);

    // "Epoch & custody" prints the readable moment, never raw updated_at_ms milliseconds.
    const epochCard = document.querySelector('section[aria-labelledby="lf-access-epoch"]')!;
    const updatedRow = [...epochCard.querySelectorAll("dl.lf-facts > div")].find(
      (row) => row.querySelector("dt")?.textContent === "Updated"
    );
    expect(updatedRow?.querySelector("dd")?.textContent).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} \(/);
    expect(updatedRow?.querySelector("dd")?.textContent).not.toMatch(/^\d{10,}$/);

    for (const forbidden of ["/fleet", "/tokens", "/audit", "/tools"]) {
      expect(server.paths().filter((path) => path === forbidden || path.startsWith(`${forbidden}/`)), forbidden).toEqual([]);
    }
    expect(document.title).toBe("Access · Summrise");
  });

  it("opens MCP access from the avatar menu even when local-only", async () => {
    makeServer("local");
    localStorage.setItem(ONBOARDED_KEY, "1");
    render(<LocalApp session={SESSION} />);
    expect(await screen.findByRole("heading", { name: "This machine", level: 1 })).toBeInTheDocument();
    fireEvent.click(screen.getByLabelText("Account menu"));
    fireEvent.click(screen.getByRole("button", { name: "MCP access" }));
    const dialog = await screen.findByRole("dialog", { name: "MCP access" });
    expect(dialog.querySelector('[data-lf-mcp-local="true"]')?.textContent).toBe("http://127.0.0.1:7777/mcp");
    expect(within(dialog).getByRole("heading", { name: "MCP clients", level: 3 })).toBeInTheDocument();
  });

  it("opens the member group panel on Close instead of the destructive Leave group", async () => {
    makeServer("joined", "member");
    localStorage.setItem(ONBOARDED_KEY, "1");
    render(<LocalApp session={SESSION} />);
    const chip = await screen.findByRole("button", { name: /Group: home/ });
    chip.focus();
    fireEvent.click(chip);
    const dialog = await screen.findByRole("dialog", { name: 'Group "home"' });
    const leave = within(dialog).getByRole("button", { name: "Leave group" });
    expect(leave).toBeEnabled();
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Close" })));
    expect(document.activeElement).not.toBe(leave);
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(chip);
  });
});

describe("group reads that fail", () => {
  it("names the group service as unavailable when create is attempted on a 404", async () => {
    makeServer("local");
    localStorage.setItem(ONBOARDED_KEY, "1");
    render(<LocalApp session={SESSION} />);
    fireEvent.click(await screen.findByRole("button", { name: /Local only/ }));
    const dialog = await screen.findByRole("dialog", { name: "Create or join a group" });
    fireEvent.change(within(dialog).getByLabelText("Group name"), { target: { value: "home" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create a group" }));
    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toMatch(/not available on this machine yet \(HTTP 404\)/);
    expect(alert.textContent).toMatch(/Nothing was changed/);
    expect(within(alert).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  });

  it("keeps cached group info and Fleet nav while the host is unreachable, with an explicit Fleet error and Retry", async () => {
    const server = makeServer("unreachable");
    localStorage.setItem(ONBOARDED_KEY, "1");
    localStorage.setItem(CACHED_GROUP_KEY, JSON.stringify(GROUP_DOC));
    window.history.replaceState(null, "", "/#fleet/overview");
    render(<LocalApp session={SESSION} />);

    // Cached group context keeps the address and the Fleet surface; the page shows an explicit
    // error with Retry instead of reading a dead host or silently dropping the Fleet nav.
    expect(await screen.findByRole("heading", { name: "Overview", level: 1 })).toBeInTheDocument();
    await waitFor(() => expect(document.querySelector('[data-lf-fleet-error="true"]')).not.toBeNull());
    const alert = document.querySelector('[data-lf-fleet-error="true"]')!;
    expect(alert.textContent).toMatch(/not answering right now/);
    expect(alert.textContent).toMatch(/group host is down/);
    expect(within(alert as HTMLElement).getByRole("button", { name: "Retry" })).toBeInTheDocument();
    expect(window.location.hash).toBe("#fleet/overview");
    expect(screen.getByRole("button", { name: /Group unreachable/ })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Fleet" })).toBeInTheDocument();
    expect(document.querySelector('[data-lf-rail-footer="true"]')?.textContent).toMatch(/Unreachable · cached info/);
    // No Fleet or audit read is issued while the host is not answering; the status probe is bounded.
    expect(server.paths()).not.toContain("/api/group/fleet");
    expect(server.paths()).not.toContain("/api/group/audit");
    for (const forbidden of ["/fleet", "/tokens", "/audit", "/tools"]) {
      expect(server.paths().filter((path) => path === forbidden || path.startsWith(`${forbidden}/`)), forbidden).toEqual([]);
    }
    // The cached facts are still in the panel.
    fireEvent.click(screen.getByRole("button", { name: /Group unreachable/ }));
    const dialog = await screen.findByRole("dialog", { name: 'Group "home"' });
    expect(within(dialog).getByRole("alert").textContent).toMatch(/did not answer/);
    expect(within(dialog).getByRole("button", { name: "Add machine" })).toBeDisabled();
    expect(within(dialog).getByRole("button", { name: "Leave group" })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Local tabs keep working while the group host is down.
    fireEvent.click(within(screen.getByRole("navigation", { name: "Machine" })).getByRole("button", { name: "Files" }));
    expect(await screen.findByRole("heading", { name: "Files" })).toBeInTheDocument();
    await waitFor(() => expect(window.location.hash).toBe("#machine/this/files"));

    // Back on a Fleet page, Retry re-reads membership; when the host returns, the reads resume.
    fireEvent.click(within(screen.getByRole("navigation", { name: "Fleet" })).getByRole("button", { name: "Machines" }));
    const retry = await screen.findByRole("button", { name: "Retry" });
    server.setMode("joined");
    fireEvent.click(retry);
    expect(await screen.findByRole("heading", { name: "Machines", level: 1 })).toBeInTheDocument();
    await waitFor(() => expect(document.querySelector('[data-lf-fleet-error="true"]')).toBeNull());
    await waitFor(() => expect(server.paths()).toContain("/api/group/fleet"));
    expect(await screen.findByRole("button", { name: /Group: home/ })).toBeInTheDocument();
  });
});
