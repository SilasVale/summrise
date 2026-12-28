/**
 * AI 接入 (DInviteAccess): DSH connect copy (never rendering the token), manual fallback,
 * invite minting with the required name / this-machine core-tool 30-minute scope, the complete
 * DSH config, the optional QR payload, and this device's active tokens with revoke.
 */
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DInviteAccess, inviteClientId, inviteDshConfig, inviteQrPayload, makeInviteCode } from "./DInviteAccess";
import { PINNED_PROFILES } from "./accessApi";

const THIS_ID = "dev-this-0001";
const GROUP_ENDPOINT = "http://127.0.0.1:18080/mcp/all";
const LOCAL_ENDPOINT = "http://127.0.0.1:18080/mcp";
const TOKEN_COMMAND = "cat /home/op/.summrise/install-token";

function jsonReply(status: number, body: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    statusText: "",
    text: async () => JSON.stringify(body),
    json: async () => body
  } as unknown as Response;
}

type Call = { url: string; method: string; body: unknown };
type TokenRow = {
  id: string;
  name: string;
  kind: string;
  device_ids: string[];
  tools?: string[];
  allow_destructive?: boolean;
  created_ms?: number;
  expires_ms?: number;
  revoked?: boolean;
};

function makeServer(options: {
  connect?: "ok" | "fail";
  tokens?: TokenRow[];
  mintFails?: boolean;
  tokensFail?: boolean;
}) {
  const calls: Call[] = [];
  let tokens: TokenRow[] = options.tokens ?? [];
  let mintSeq = 0;
  const config = [
    "- id: mcp-summrise-local",
    "  name: '@deepseek-ai/dsh-mcp-client'",
    "  config:",
    "    serverName: summrise",
    "    transport: streamable-http",
    `    url: ${LOCAL_ENDPOINT}`,
    "    headers:",
    "      Authorization: 'Bearer LOCAL-SECRET-TOKEN'",
    "      X-Summrise-Client-Id: dsh-local",
    "      X-Summrise-Client-Name: DeepSeek Harness",
    "    toolLoading: on-demand",
    ""
  ].join("\n");
  const fetchFn = async (input: string, init?: RequestInit): Promise<Response> => {
    const url = String(input);
    const method = (init?.method ?? "GET").toUpperCase();
    let body: unknown = null;
    if (typeof init?.body === "string" && init.body !== "") {
      try {
        body = JSON.parse(init.body);
      } catch {
        body = init.body;
      }
    }
    calls.push({ url, method, body });
    if (url === "/api/local/clients") {
      return jsonReply(200, {
        v: 1,
        profiles: { core: { tools: ["task.begin", "runs.exec"] }, full: { tools: ["task.begin", "runs.exec", "plugins.list"] } },
        clients: [
          { client_key: "local:dev", credential: { kind: "install", id: "install" }, client: { name: "DSH", version: "0.9.0" }, connected: true, tools_profile: "core", last_seen_ms: Date.now() - 5_000 }
        ]
      });
    }
    if (url === "/api/local/connect" && method === "POST") {
      if (options.connect === "fail") return jsonReply(503, { error: "install_token_unavailable" });
      return jsonReply(200, { endpoint: LOCAL_ENDPOINT, token: "LOCAL-SECRET-TOKEN", config });
    }
    if (url === "/api/group/tokens" && method === "GET") {
      if (options.tokensFail === true) return jsonReply(503, { error: "group_unavailable" });
      return jsonReply(200, { tokens, token_epoch: 3, synced_ms: Date.now() });
    }
    if (url === "/api/group/tokens" && method === "POST") {
      if (options.mintFails === true) return jsonReply(403, { error: { code: "admin_required", message: "admin only" }, message: "admin only" });
      mintSeq += 1;
      const record: TokenRow = {
        id: `tok-inv-${mintSeq}`,
        name: String((body as { name?: string }).name ?? "invite"),
        kind: "fleet",
        device_ids: (body as { device_ids?: string[] }).device_ids ?? [],
        tools: (body as { tools?: string[] }).tools ?? [],
        allow_destructive: (body as { allow_destructive?: boolean }).allow_destructive === true,
        created_ms: Date.now(),
        expires_ms: Date.now() + (((body as { expires_in_s?: number }).expires_in_s ?? 1800) * 1000),
        revoked: false
      };
      tokens = [...tokens, record];
      return jsonReply(200, { token: "INVITE-SECRET-TOKEN", token_record: record, state: "applied" });
    }
    const revoke = /^\/api\/group\/tokens\/(.+)$/.exec(url);
    if (revoke !== null && method === "DELETE") {
      const id = decodeURIComponent(revoke[1]!);
      tokens = tokens.map((row) => (row.id === id ? { ...row, revoked: true } : row));
      return jsonReply(200, { already: false, pending_sync: false, state: "applied" });
    }
    return jsonReply(404, { error: "not_found" });
  };
  return {
    fetchFn,
    calls,
    tokens: () => tokens,
    posts: (path: string) => calls.filter((call) => call.url === path && call.method === "POST"),
    deletes: () => calls.filter((call) => call.method === "DELETE")
  };
}

const BASE_PROPS = {
  joined: false,
  groupName: null,
  groupEndpoint: GROUP_ENDPOINT,
  localEndpoint: LOCAL_ENDPOINT,
  tokenFile: "/home/op/.summrise/install-token",
  tokenCommand: TOKEN_COMMAND,
  thisId: THIS_ID,
  thisName: "workshop"
};

let clipboardText = "";
beforeEach(() => {
  clipboardText = "";
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: vi.fn(async (text: string) => {
        clipboardText = text;
      })
    }
  });
  localStorage.clear();
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("AI 接入 — this machine / connect DSH", () => {
  it("copies the complete DSH config from POST /api/local/connect and never renders the token inline", async () => {
    const server = makeServer({ connect: "ok" });
    render(<DInviteAccess {...BASE_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-clients]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-invite-connect-copy]")!);
    await waitFor(() => expect(clipboardText).toContain("Authorization: 'Bearer LOCAL-SECRET-TOKEN'"));
    expect(clipboardText).toContain("url: http://127.0.0.1:18080/mcp");
    expect(clipboardText).toContain("X-Summrise-Client-Id: dsh-local");
    expect(clipboardText).toContain("toolLoading: on-demand");
    expect(server.posts("/api/local/connect")).toHaveLength(1);
    // The plaintext token is never rendered anywhere in the panel.
    expect(document.body.textContent ?? "").not.toContain("LOCAL-SECRET-TOKEN");
    expect(document.querySelector("[data-lf-invite-connect-status]")?.getAttribute("data-lf-invite-connect-status")).toBe("copied");
    expect(document.querySelector("[data-lf-invite-connect-fallback]")).toBeNull();
    // The read-only AI clients list shows the connected client.
    expect(document.querySelector('[data-lf-invite-client="local:dev"]')?.textContent ?? "").toContain("DSH");
  });

  it("falls back to the manual endpoint + token command when the connect route fails", async () => {
    const server = makeServer({ connect: "fail" });
    render(<DInviteAccess {...BASE_PROPS} fetchFn={server.fetchFn} />);
    fireEvent.click(document.querySelector("[data-lf-invite-connect-copy]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-connect-fallback]")).toBeTruthy());
    const fallback = document.querySelector("[data-lf-invite-connect-fallback]")!;
    expect(fallback.textContent ?? "").toContain(LOCAL_ENDPOINT);
    expect(fallback.querySelector("[data-lf-invite-fallback-command]")?.textContent).toBe(TOKEN_COMMAND);
    expect(fallback.textContent ?? "").toContain("install_token_unavailable");
    await waitFor(() =>
      expect(document.querySelector("[data-lf-invite-connect-status]")?.getAttribute("data-lf-invite-connect-status")).toBe("failed")
    );
    fireEvent.click(document.querySelector("[data-lf-invite-copy-token-command]")!);
    await waitFor(() => expect(clipboardText).toBe(TOKEN_COMMAND));
    expect(document.body.textContent ?? "").not.toContain("LOCAL-SECRET-TOKEN");
  });

  it("keeps the manual MCP section collapsed and available with endpoints and the token command", () => {
    const server = makeServer({});
    render(<DInviteAccess {...BASE_PROPS} fetchFn={server.fetchFn} />);
    const details = document.querySelector("[data-lf-invite-manual]") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(details.textContent ?? "").toContain("手动配置 MCP");
    expect(document.querySelector("[data-lf-invite-token-file]")?.textContent).toBe("/home/op/.summrise/install-token");
    expect(document.querySelector("[data-lf-invite-token-command]")?.textContent).toBe(TOKEN_COMMAND);
    expect(document.querySelector("[data-lf-invite-local-endpoint]")?.textContent).toBe(LOCAL_ENDPOINT);
    // No approval policy editor or policy controls on the product path.
    expect(document.querySelector("[data-lf-policy]")).toBeNull();
    expect(document.body.textContent ?? "").not.toMatch(/允许一次|拒绝/);
    expect(document.querySelector("[data-lf-invite-approval-note]")?.textContent ?? "").toContain("Stop AI Work");
  });
});

describe("AI 接入 — invite another client", () => {
  const joinedProps = { ...BASE_PROPS, joined: true, groupName: "home" };

  it("shows 加入群组后可用 and reads no tokens while standalone", async () => {
    const server = makeServer({});
    render(<DInviteAccess {...BASE_PROPS} fetchFn={server.fetchFn} />);
    expect(document.querySelector("[data-lf-invite-needs-group]")?.textContent ?? "").toContain("加入群组后可用");
    expect(document.querySelector("[data-lf-invite-policy-note]")?.textContent ?? "").toContain("群组策略变更");
    expect(document.querySelector("[data-lf-invite-name]")).toBeNull();
    expect(document.querySelector("[data-lf-invite-mint]")).toBeNull();
    await waitFor(() => expect(document.querySelector("[data-lf-invite-clients]")).toBeTruthy());
    expect(server.calls.some((call) => call.url === "/api/group/tokens")).toBe(false);
  });

  it("requires 接入对象, mints a 30-minute this-machine core-tool token, copies the full DSH config and shows a QR", async () => {
    const old = Date.now() - 60_000;
    const server = makeServer({
      tokens: [
        { id: "tok-old", name: "旧邀请", kind: "fleet", device_ids: [THIS_ID], tools: [...PINNED_PROFILES.core], created_ms: old, expires_ms: old + 1_800_000, revoked: false },
        { id: "tok-other", name: "别的机器", kind: "fleet", device_ids: ["dev-other"], created_ms: old, expires_ms: old + 1_800_000, revoked: false }
      ]
    });
    render(<DInviteAccess {...joinedProps} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector('[data-lf-invite-token="tok-old"]')).toBeTruthy());
    expect(document.querySelector('[data-lf-invite-token="tok-other"]')).toBeNull();
    expect(document.querySelector("[data-lf-invite-scope]")?.textContent ?? "").toContain("仅本机");

    // Required name: an empty submit shows the error and sends nothing.
    fireEvent.click(document.querySelector("[data-lf-invite-mint]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-error]")?.textContent ?? "").toContain("请填写接入对象"));
    expect(server.posts("/api/group/tokens")).toHaveLength(0);

    fireEvent.change(document.querySelector("[data-lf-invite-name]")!, { target: { value: "李工的 DSH" } });
    fireEvent.click(document.querySelector("[data-lf-invite-mint]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-result]")).toBeTruthy());
    const posts = server.posts("/api/group/tokens");
    expect(posts).toHaveLength(1);
    expect(posts[0]!.body).toEqual({
      name: "李工的 DSH",
      device_ids: [THIS_ID],
      allow_destructive: false,
      tools: [...PINNED_PROFILES.core],
      expires_in_s: 1800
    });
    const body = posts[0]!.body as { tools: string[] };
    expect(body.tools).not.toContain("plugins.add");
    expect(body.tools).not.toContain("plugins.remove");

    // Short code is shown; the invite token itself never appears in the page text.
    const code = document.querySelector("[data-lf-invite-code]")?.textContent ?? "";
    expect(code).toMatch(/^smr-inv-[A-Z2-9]{4}-[A-Z2-9]{4}$/);
    expect(document.querySelector("[data-lf-invite-meta]")?.textContent ?? "").toContain("李工的 DSH");
    expect(document.querySelector("[data-lf-invite-meta]")?.textContent ?? "").toContain("仅本机");
    expect(document.querySelector("[data-lf-invite-meta]")?.textContent ?? "").toContain("标准工具");
    expect(document.body.textContent ?? "").not.toContain("INVITE-SECRET-TOKEN");

    // 复制接入信息: the complete DSH config + scope/expiry note.
    fireEvent.click(document.querySelector("[data-lf-invite-copy]")!);
    await waitFor(() => expect(clipboardText).toContain("INVITE-SECRET-TOKEN"));
    expect(clipboardText).toContain(`url: ${GROUP_ENDPOINT}`);
    expect(clipboardText).toContain("Authorization: 'Bearer INVITE-SECRET-TOKEN'");
    expect(clipboardText).toContain(`X-Summrise-Client-Id: ${inviteClientId(code)}`);
    expect(clipboardText).toMatch(/X-Summrise-Client-Id: invite-smr-inv-[a-z2-9-]+/);
    expect(clipboardText).toContain("X-Summrise-Client-Name: DSH");
    expect(clipboardText).toContain("toolLoading: on-demand");
    expect(clipboardText).toContain("李工的 DSH");
    expect(clipboardText).toContain("仅本机");
    expect(clipboardText).toContain("30 分钟");
    expect(document.querySelector("[data-lf-invite-copy]")?.textContent).toContain("已复制接入信息");

    // Optional QR: the same payload (summrise://invite?...), not a public URL.
    expect(document.querySelector("[data-lf-invite-qr]")).toBeNull();
    fireEvent.click(document.querySelector("[data-lf-invite-qr-toggle]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-qr]")).toBeTruthy());
    const qr = document.querySelector("[data-lf-invite-qr]") as HTMLImageElement;
    expect(qr.getAttribute("src") ?? "").toMatch(/^data:image\/svg\+xml;charset=utf-8,/);
    const svg = decodeURIComponent((qr.getAttribute("src") ?? "").replace(/^data:image\/svg\+xml;charset=utf-8,/, ""));
    expect(svg).toContain("<svg ");
    expect(document.body.textContent ?? "").not.toContain("INVITE-SECRET-TOKEN");

    // The minted token joins the refreshed list (this device only); revoking a row calls DELETE.
    await waitFor(() => expect(document.querySelector('[data-lf-invite-token="tok-inv-1"]')).toBeTruthy());
    fireEvent.click(document.querySelector('[data-lf-invite-revoke="tok-old"]')!);
    await waitFor(() => expect(server.deletes().some((call) => call.url === "/api/group/tokens/tok-old")).toBe(true));
    await waitFor(() => expect(document.querySelector('[data-lf-invite-token="tok-old"]')).toBeNull());
    expect(document.querySelector('[data-lf-invite-token="tok-inv-1"]')).toBeTruthy();
    expect(document.querySelector('[data-lf-invite-token="tok-other"]')).toBeNull();
  });

  it("revokes the freshly minted invite from the result card (current invite)", async () => {
    const server = makeServer({});
    render(<DInviteAccess {...joinedProps} fetchFn={server.fetchFn} />);
    fireEvent.change(document.querySelector("[data-lf-invite-name]")!, { target: { value: "王工的 DSH" } });
    fireEvent.click(document.querySelector("[data-lf-invite-mint]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-result]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-invite-revoke-current]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-result]")).toBeNull());
    expect(server.deletes().map((call) => call.url)).toContain("/api/group/tokens/tok-inv-1");
    await waitFor(() => expect(document.querySelector('[data-lf-invite-token="tok-inv-1"]')).toBeNull());
  });

  it("shows a server error when minting is refused and keeps the name for retry", async () => {
    const server = makeServer({ mintFails: true });
    render(<DInviteAccess {...joinedProps} fetchFn={server.fetchFn} />);
    fireEvent.change(document.querySelector("[data-lf-invite-name]")!, { target: { value: "李工的 DSH" } });
    fireEvent.click(document.querySelector("[data-lf-invite-mint]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-error]")).toBeTruthy());
    expect(document.querySelector("[data-lf-invite-result]")).toBeNull();
    expect((document.querySelector("[data-lf-invite-name]") as HTMLInputElement).value).toBe("李工的 DSH");
  });

  it("keeps an honest error when the token list cannot be read", async () => {
    const server = makeServer({ tokensFail: true });
    render(<DInviteAccess {...joinedProps} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-invite-tokens-error]")).toBeTruthy());
    expect(document.querySelector("[data-lf-invite-tokens-error]")?.textContent ?? "").toContain("无法读取令牌列表");
  });
});

describe("invite helpers", () => {
  it("builds a short identification code, a sanitized client id and a summrise:// payload", () => {
    expect(makeInviteCode()).toMatch(/^smr-inv-[A-Z2-9]{4}-[A-Z2-9]{4}$/);
    expect(makeInviteCode()).not.toBe(makeInviteCode());
    expect(inviteClientId("smr-inv-4K7Q-9M2X")).toBe("invite-smr-inv-4k7q-9m2x");
    expect(inviteClientId('bad code!<>&"')).toBe("invite-badcode");
    const payload = inviteQrPayload({ code: "smr-inv-4K7Q-9M2X", name: "李工的 DSH", token: "t" }, GROUP_ENDPOINT);
    expect(payload.startsWith("summrise://invite?")).toBe(true);
    const query = new URLSearchParams(payload.slice("summrise://invite?".length));
    expect(query.get("code")).toBe("smr-inv-4K7Q-9M2X");
    expect(query.get("endpoint")).toBe(GROUP_ENDPOINT);
    expect(query.get("token")).toBe("t");
    expect(query.get("name")).toBe("李工的 DSH");
    const config = inviteDshConfig(
      { code: "smr-inv-4K7Q-9M2X", name: "Li", token: "t", expiresAtMs: Date.now() + 1_800_000, clientId: "invite-smr-inv-4k7q-9m2x" },
      GROUP_ENDPOINT
    );
    expect(config).toContain("X-Summrise-Client-Name: DSH");
    expect(config).toContain("toolLoading: on-demand");
    expect(config).toContain("X-Summrise-Client-Id: invite-smr-inv-4k7q-9m2x");
  });
});
