/**
 * One-button AI access (DInviteAccess): the first level has no inputs and one primary action;
 * joined connects mint a this-machine fleet token, standalone copies the local install-token
 * connection, the merged list disconnects fleet tokens by revoke and the install row by rotating
 * the install token, and the advanced block holds the temporary/read-only and reference paths.
 */
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DInviteAccess,
  buildAiRows,
  clientIdForToken,
  connectionQrPayload,
  connectionText,
  connectionUri,
  localAllEndpoint,
  nextAiLabel,
  type AiConnection
} from "./DInviteAccess";
import { PINNED_PROFILES, type AccessClient } from "./accessApi";
import type { HostlessToken } from "./localGroupModel";

const THIS_ID = "dev-this-0001";
const OTHER_ID = "dev-other-0002";
const HARNESS_ID = "tok-harness";
const INSTALL_TOKEN = "INSTALL-SECRET-TOKEN";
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
  expires_ms?: number | null;
  revoked?: boolean;
};
type ClientRow = Record<string, unknown>;

function fleetClient(id: string, label: string, connected: boolean, lastSeen: number | null): ClientRow {
  return {
    client_key: `token:${id}`,
    credential: { kind: "fleet_token", id },
    label,
    client: { name: label, version: "0.4.0" },
    connected,
    tools_profile: "core",
    last_seen_ms: lastSeen,
    recent_task: null
  };
}

function installClient(connected: boolean, lastSeen: number | null): ClientRow {
  return {
    client_key: "install",
    credential: { kind: "install_token", id: "install" },
    label: "本机 AI",
    client: { name: "DeepSeek Harness", version: "0.4.0" },
    connected,
    tools_profile: "core",
    last_seen_ms: lastSeen,
    recent_task: null
  };
}

function makeServer(options: {
  installConnected?: boolean;
  tokens?: TokenRow[];
  mintError?: "admin_required" | "failed";
  connectFails?: boolean;
  rotateFails?: boolean;
  tokensFail?: boolean;
  clientsFail?: boolean;
} = {}) {
  const calls: Call[] = [];
  const now = Date.now();
  const control = {
    clientsFail: options.clientsFail === true,
    tokensFail: options.tokensFail === true,
    installToken: INSTALL_TOKEN
  };
  let installConnected = options.installConnected ?? true;
  let installLastSeen: number | null = now - 2_000;
  let tokens: TokenRow[] = options.tokens ?? [
    {
      id: HARNESS_ID,
      name: "DeepSeek Harness",
      kind: "fleet",
      device_ids: [THIS_ID, OTHER_ID, "dev-third"],
      tools: [...PINNED_PROFILES.core],
      allow_destructive: true,
      created_ms: now - 90_000,
      expires_ms: null,
      revoked: false
    }
  ];
  let clients: ClientRow[] = [];
  const rebuildClients = () => {
    clients = [installClient(installConnected, installLastSeen)];
    for (const token of tokens) {
      if (token.revoked === true) continue;
      clients.push(fleetClient(token.id, token.name, false, token.id === HARNESS_ID ? now - 5_000 : null));
    }
  };
  rebuildClients();
  let mintSeq = 0;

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
    if (url === "/api/local/clients" && method === "GET") {
      if (control.clientsFail) return jsonReply(503, { error: "clients_unavailable" });
      return jsonReply(200, {
        v: 1,
        profiles: { core: { tools: [...PINNED_PROFILES.core] }, full: { tools: [...PINNED_PROFILES.full] } },
        clients
      });
    }
    if (url === "/api/local/connect" && method === "POST") {
      if (options.connectFails === true) return jsonReply(503, { error: "install_token_unavailable" });
      return jsonReply(200, {
        endpoint: LOCAL_ENDPOINT,
        token: control.installToken,
        config: "- id: mcp-summrise-local\n  config:\n    url: " + LOCAL_ENDPOINT
      });
    }
    if (url === "/api/local/install-token/rotate" && method === "POST") {
      if (options.rotateFails === true) return jsonReply(500, { error: "install_token_write_failed" });
      control.installToken = "ROTATED-INSTALL-TOKEN";
      installConnected = false;
      installLastSeen = now;
      rebuildClients();
      return jsonReply(200, { rotated: true });
    }
    if (url === "/api/group/tokens" && method === "GET") {
      if (control.tokensFail) return jsonReply(503, { error: "group_unavailable" });
      return jsonReply(200, { tokens, token_epoch: 3, synced_ms: now, pending_ops: 0 });
    }
    if (url === "/api/group/tokens" && method === "POST") {
      if (options.mintError === "admin_required") {
        return jsonReply(403, { error: { code: "admin_required", message: "admin only" }, message: "admin only" });
      }
      if (options.mintError === "failed") return jsonReply(503, { error: "group_unavailable", message: "group unavailable" });
      mintSeq += 1;
      const inputBody = (body ?? {}) as { name?: string; device_ids?: string[]; allow_destructive?: boolean; tools?: string[]; expires_in_s?: number };
      const id = `tok-new-${mintSeq}`;
      const record: TokenRow = {
        id,
        name: String(inputBody.name ?? "AI"),
        kind: "fleet",
        device_ids: inputBody.device_ids ?? [],
        tools: inputBody.tools ?? [...PINNED_PROFILES.core, ...PINNED_PROFILES.full],
        allow_destructive: inputBody.allow_destructive === true,
        created_ms: now,
        expires_ms: typeof inputBody.expires_in_s === "number" ? now + inputBody.expires_in_s * 1000 : null,
        revoked: false
      };
      tokens = [...tokens, record];
      rebuildClients();
      return jsonReply(200, { token: `srm_${id.padEnd(64, "b")}`, token_record: record, pending_sync: false });
    }
    const revoke = /^\/api\/group\/tokens\/(.+)$/.exec(url);
    if (revoke !== null && method === "DELETE") {
      const id = decodeURIComponent(revoke[1]!);
      tokens = tokens.map((row) => (row.id === id ? { ...row, revoked: true } : row));
      rebuildClients();
      return jsonReply(200, { already: false, pending_sync: false, state: "applied" });
    }
    return jsonReply(404, { error: "not_found" });
  };
  return {
    fetchFn,
    calls,
    control,
    posts: (path: string) => calls.filter((call) => call.url === path && call.method === "POST"),
    deletes: () => calls.filter((call) => call.method === "DELETE"),
    tokens: () => tokens,
    clients: () => clients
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
const JOINED_PROPS = { ...BASE_PROPS, joined: true, groupName: "home" };

let clipboardText = "";
let clipboardWrites = 0;
let clipboardFails = false;
beforeEach(() => {
  clipboardText = "";
  clipboardWrites = 0;
  clipboardFails = false;
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: vi.fn(async (text: string) => {
        clipboardWrites += 1;
        if (clipboardFails) throw new Error("clipboard blocked");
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

describe("one-button AI access — first level", () => {
  it("shows one primary action, no inputs, and keeps advanced closed by default", async () => {
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    expect(document.querySelectorAll("input, textarea, select")).toHaveLength(0);
    expect(document.querySelectorAll("[data-lf-ai-connect]")).toHaveLength(1);
    const main = document.querySelector("[data-lf-ai-main]")!;
    expect(main.textContent ?? "").toContain("连接 AI");
    expect(main.textContent ?? "").toContain("不需要填写任何内容");
    expect(main.textContent ?? "").not.toContain("fleet_token");
    expect(main.textContent ?? "").not.toContain("install_token");
    expect(main.textContent ?? "").not.toContain("MCP");
    expect(main.textContent ?? "").not.toContain("Offline");
    expect(main.textContent ?? "").not.toContain("Standard tools");
    const advanced = document.querySelector("[data-lf-ai-advanced]") as HTMLDetailsElement;
    expect(advanced.open).toBe(false);
    expect(advanced.textContent ?? "").toContain("手动配置 MCP");
    expect(document.querySelector("[data-lf-ai-approval-note]")?.textContent ?? "").toContain("Stop AI Work");
    expect(document.querySelector("[data-lf-ai-connect-result]")).toBeNull();
    expect(document.querySelector("[data-lf-ai-list]")?.textContent ?? "").toContain("AI 连接");
    const listNote = document.querySelector("[data-lf-ai-list-note]")?.textContent ?? "";
    expect(listNote).toContain("本机 AI");
    expect(listNote).toContain("AI 1");
  });

  it("tells a non-admin member where a connection code comes from before they click", async () => {
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} isAdmin={false} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    const note = document.querySelector("[data-lf-ai-member-note]");
    expect(note?.textContent ?? "").toContain("不是群组管理员");
    expect(note?.textContent ?? "").toContain("仍可查看已有连接");
  });

  it("mints one this-machine long-lived operating token, auto-copies the code and shows the QR", async () => {
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-ai-connect]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-connect-result]")).toBeTruthy());
    const posts = server.posts("/api/group/tokens");
    expect(posts).toHaveLength(1);
    expect(posts[0]!.body).toEqual({
      name: "AI 1",
      device_ids: [THIS_ID],
      allow_destructive: true
    });
    expect(document.querySelector("[data-lf-ai-connect-status]")?.getAttribute("data-lf-ai-connect-status")).toBe("copied");
    expect(clipboardWrites).toBe(1);
    expect(clipboardText).toContain("summrise://connect?");
    expect(clipboardText).toContain(`endpoint / 地址: ${GROUP_ENDPOINT}`);
    expect(clipboardText).toContain("client id / 客户端 ID: ai-tok-new-1");
    expect(clipboardText).toContain("client name / 客户端名称: AI 1");
    expect(clipboardText).toContain("permission / 权限: may view and operate this computer");
    expect(clipboardText).toContain("expiry / 期限: until disconnected");
    const qr = document.querySelector("[data-lf-ai-connect-qr]") as HTMLImageElement;
    expect(qr.getAttribute("src") ?? "").toMatch(/^data:image\/svg\+xml;charset=utf-8,/);
    expect(decodeURIComponent((qr.getAttribute("src") ?? "").replace(/^data:image\/svg\+xml;charset=utf-8,/, ""))).toContain("<svg ");
    const connectPrompt = document.querySelector(".dconn-result-prompt")?.textContent ?? "";
    expect(connectPrompt).toContain("复制后粘贴到你的客户端");
    expect(connectPrompt).not.toContain("扫码");
    // The connection code is a credential: it is copied and drawn, never inline token text.
    expect(document.body.textContent ?? "").not.toContain("srm_tok-new-1");
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="token:tok-new-1"]')).toBeTruthy());
    expect((document.querySelector('[data-lf-ai-client="token:tok-new-1"]')?.textContent ?? "")).toContain("等待连接");
    expect((document.querySelector("[data-lf-ai-main]")?.textContent ?? "")).toContain("AI 可以查看和操作这台电脑");
  });

  it("does not mint again when the existing code is copied", async () => {
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-ai-connect]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-connect-result]")).toBeTruthy());
    clipboardText = "";
    clipboardWrites = 0;
    fireEvent.click(document.querySelector("[data-lf-ai-connect-copy]")!);
    await waitFor(() => expect(clipboardText).toContain("summrise://connect?"));
    expect(server.posts("/api/group/tokens")).toHaveLength(1);
    expect(clipboardWrites).toBe(1);
  });

  it("uses the local install-token connection when standalone and never calls the group token API", async () => {
    const server = makeServer({ installConnected: false });
    render(<DInviteAccess {...BASE_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-list-empty]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-ai-connect]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-connect-result]")).toBeTruthy());
    expect(server.posts("/api/local/connect")).toHaveLength(1);
    expect(server.calls.some((call) => call.url === "/api/group/tokens")).toBe(false);
    expect(clipboardText).toContain(`endpoint / 地址: ${LOCAL_ENDPOINT}`);
    expect(clipboardText).toContain("token / 令牌: INSTALL-SECRET-TOKEN");
    expect(clipboardText).toContain("client id / 客户端 ID: dsh-local");
    expect(clipboardText).toContain("client name / 客户端名称: DeepSeek Harness");
    expect(document.body.textContent ?? "").not.toContain("INSTALL-SECRET-TOKEN");
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="install"]')).toBeTruthy());
    expect((document.querySelector('[data-lf-ai-client="install"]')?.textContent ?? "")).toContain("等待连接");
  });

  it("keeps a retryable copy action when auto-copy is blocked", async () => {
    clipboardFails = true;
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-ai-connect]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-connect-result]")).toBeTruthy());
    expect(document.querySelector("[data-lf-ai-connect-status]")?.getAttribute("data-lf-ai-connect-status")).toBe("ready");
    expect(document.querySelector("[data-lf-ai-connect-copy]")).toBeTruthy();
    expect(document.body.textContent ?? "").not.toContain("srm_tok-new-1");
    clipboardFails = false;
    fireEvent.click(document.querySelector("[data-lf-ai-connect-copy]")!);
    await waitFor(() => expect(clipboardText).toContain("summrise://connect?"));
    expect(document.querySelector("[data-lf-ai-connect-status]")?.getAttribute("data-lf-ai-connect-status")).toBe("copied");
  });

  it("names the next action when the joined mint is refused for an admin reason", async () => {
    const server = makeServer({ mintError: "admin_required" });
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-ai-connect]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-connect-error]")).toBeTruthy());
    const error = document.querySelector("[data-lf-ai-connect-error]")?.textContent ?? "";
    expect(error).toContain("不是群组管理员");
    expect(error).toContain("高级选项");
    expect(document.querySelector("[data-lf-ai-connect-result]")).toBeNull();
    expect((document.querySelector("[data-lf-ai-connect]") as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows the manual-setup next action when the local credential is unavailable", async () => {
    const server = makeServer({ connectFails: true, installConnected: false });
    render(<DInviteAccess {...BASE_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-list-empty]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-ai-connect]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-connect-error]")).toBeTruthy());
    expect(document.querySelector("[data-lf-ai-connect-error]")?.textContent ?? "").toContain("手动配置 MCP");
  });
});

describe("one-button AI access — merged list and disconnect", () => {
  it("lists verified clients with plain status and scope, without token-kind labels or Offline", async () => {
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    const text = document.querySelector("[data-lf-ai-list]")?.textContent ?? "";
    expect(text).toContain("DeepSeek Harness");
    expect(text).toContain("3 台电脑");
    expect(text).toContain("长期有效");
    expect(text).toContain("可操作");
    expect(text).toContain("本机 AI");
    expect(text).not.toContain("fleet_token");
    expect(text).not.toContain("install_token");
    expect(text).not.toContain("Offline");
    expect(text).not.toContain("Standard tools");
    expect(document.querySelector('[data-lf-ai-client="token:tok-harness"]')?.getAttribute("data-lf-ai-client-status")).toBe("seen");
  });

  it("hides an unused install-token row and shows it only once this page generated a local code", () => {
    const clients: AccessClient[] = [
      {
        clientKey: "install",
        credentialKind: "install_token",
        credentialId: "install",
        label: "本机 AI",
        client: null,
        connected: false,
        profile: "core",
        lastSeenMs: null,
        recentTask: null
      }
    ];
    const empty = buildAiRows({
      clients,
      tokens: [],
      thisId: THIS_ID,
      joined: false,
      localGenerated: false,
      pending: [],
      nowMs: Date.now()
    });
    expect(empty).toHaveLength(0);
    const generated = buildAiRows({
      clients,
      tokens: [],
      thisId: THIS_ID,
      joined: false,
      localGenerated: true,
      pending: [],
      nowMs: Date.now()
    });
    expect(generated).toHaveLength(1);
    expect(generated[0]!.kind).toBe("install");
    expect(generated[0]!.waiting).toBe(true);
  });

  it("revokes a multi-computer fleet token only after the inline confirmation", async () => {
    const onChanged = vi.fn();
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} onChanged={onChanged} />);
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="token:tok-harness"]')).toBeTruthy());
    fireEvent.click(document.querySelector('[data-lf-ai-client="token:tok-harness"] [data-lf-ai-client-disconnect]')!);
    const confirm = document.querySelector("[data-lf-ai-confirm]")!;
    expect(confirm.textContent ?? "").toContain("3 台电脑");
    expect(server.deletes()).toHaveLength(0);
    fireEvent.click(document.querySelector("[data-lf-ai-confirm-cancel]")!);
    expect(document.querySelector("[data-lf-ai-confirm]")).toBeNull();
    expect(server.deletes()).toHaveLength(0);

    fireEvent.click(document.querySelector('[data-lf-ai-client="token:tok-harness"] [data-lf-ai-client-disconnect]')!);
    fireEvent.click(document.querySelector("[data-lf-ai-confirm-disconnect]")!);
    await waitFor(() => expect(server.deletes().some((call) => call.url === `/api/group/tokens/${HARNESS_ID}`)).toBe(true));
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="token:tok-harness"]')).toBeNull());
    expect(onChanged).toHaveBeenCalled();
  });

  it("disconnects the 本机 AI row by rotating the install token, not by revoking a fleet token", async () => {
    const onChanged = vi.fn();
    const server = makeServer({ installConnected: true });
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} onChanged={onChanged} />);
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="install"]')).toBeTruthy());
    fireEvent.click(document.querySelector('[data-lf-ai-client="install"] [data-lf-ai-client-disconnect]')!);
    expect(document.querySelector("[data-lf-ai-confirm]")?.textContent ?? "").toContain("本机凭证");
    fireEvent.click(document.querySelector("[data-lf-ai-confirm-disconnect]")!);
    await waitFor(() => expect(server.posts("/api/local/install-token/rotate")).toHaveLength(1));
    expect(server.deletes()).toHaveLength(0);
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="install"]')).toBeNull());
    expect(onChanged).toHaveBeenCalled();
  });

  it("shows a retryable list error when the client read fails", async () => {
    const server = makeServer({ clientsFail: true, tokensFail: true });
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-list-error]")).toBeTruthy());
    server.control.clientsFail = false;
    server.control.tokensFail = false;
    fireEvent.click(document.querySelector("[data-lf-ai-list-retry]")!);
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="token:tok-harness"]')).toBeTruthy());
  });

  it("keeps the verified client rows when the admin token read is unavailable", async () => {
    const server = makeServer({ tokensFail: true });
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="token:tok-harness"]')).toBeTruthy());
    expect(document.querySelector("[data-lf-ai-list-error]")).toBeNull();
  });
});

describe("one-button AI access — advanced exceptions", () => {
  it("mints a 30-minute core-tools read-only token from the advanced block with no name input", async () => {
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    fireEvent.click(document.querySelector("[data-lf-ai-temp-mint]")!);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-temp-result]")).toBeTruthy());
    const posts = server.posts("/api/group/tokens");
    expect(posts).toHaveLength(1);
    expect(posts[0]!.body).toEqual({
      name: "AI 1",
      device_ids: [THIS_ID],
      allow_destructive: false,
      tools: [...PINNED_PROFILES.core],
      expires_in_s: 1800
    });
    expect(document.querySelector("[data-lf-ai-temp-status]")?.getAttribute("data-lf-ai-temp-status")).toBe("copied");
    expect(clipboardText).toContain("permission / 权限: view only");
    expect(clipboardText).toContain("expiry / 期限: 30 minutes");
    expect(document.querySelector("[data-lf-ai-temp-qr]")).toBeTruthy();
    const tempPrompt = document.querySelector("[data-lf-ai-temp-result] .dconn-result-prompt")?.textContent ?? "";
    expect(tempPrompt).toContain("复制后粘贴到你的客户端");
    expect(tempPrompt).not.toContain("扫码");
    expect(document.body.textContent ?? "").not.toContain("srm_tok-new-1");
    await waitFor(() => expect(document.querySelector('[data-lf-ai-client="token:tok-new-1"]')).toBeTruthy());
    expect((document.querySelector('[data-lf-ai-client="token:tok-new-1"]')?.textContent ?? "")).toContain("30 分钟内有效");
    expect((document.querySelector('[data-lf-ai-client="token:tok-new-1"]')?.textContent ?? "")).toContain("只读");
  });

  it("keeps manual facts and approval/emergency reference in advanced, not in the main card", async () => {
    const server = makeServer();
    render(<DInviteAccess {...JOINED_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-clients]")).toBeTruthy());
    const advanced = document.querySelector("[data-lf-ai-advanced]") as HTMLDetailsElement;
    expect(advanced.open).toBe(false);
    expect(document.querySelector("[data-lf-ai-token-file]")?.textContent).toBe("/home/op/.summrise/install-token");
    expect(document.querySelector("[data-lf-ai-token-command]")?.textContent).toBe(TOKEN_COMMAND);
    expect(document.querySelector("[data-lf-ai-local-endpoint]")?.textContent).toBe(LOCAL_ENDPOINT);
    expect(document.querySelector("[data-lf-ai-group-endpoint]")?.textContent).toBe(GROUP_ENDPOINT);
    const main = document.querySelector("[data-lf-ai-main]")?.textContent ?? "";
    expect(main).not.toContain("Stop AI Work");
    expect(main).not.toContain("审批");
    expect((document.querySelector("[data-lf-ai-help]")?.textContent ?? "")).toContain("Stop AI Work");
    expect((document.querySelector("[data-lf-ai-help]")?.textContent ?? "")).toContain("群组策略变更");
  });

  it("shows 加入群组后可用 for the temporary path on a standalone machine", async () => {
    const server = makeServer({ installConnected: false });
    render(<DInviteAccess {...BASE_PROPS} fetchFn={server.fetchFn} />);
    await waitFor(() => expect(document.querySelector("[data-lf-ai-list-empty]")).toBeTruthy());
    expect(document.querySelector("[data-lf-ai-advanced-temp]")?.textContent ?? "").toContain("加入群组后可用");
    expect(document.querySelector("[data-lf-ai-temp-mint]")).toBeNull();
  });
});

describe("connection helpers", () => {
  it("derives the local /mcp/all endpoint and the next automatic label", () => {
    expect(localAllEndpoint("http://127.0.0.1:18080/mcp")).toBe("http://127.0.0.1:18080/mcp/all");
    expect(localAllEndpoint("http://127.0.0.1:18080/mcp/")).toBe("http://127.0.0.1:18080/mcp/all");
    expect(localAllEndpoint("http://127.0.0.1:18080/mcp/all")).toBe("http://127.0.0.1:18080/mcp/all");
    expect(nextAiLabel([])).toBe("AI 1");
    expect(nextAiLabel(["DeepSeek Harness", "AI 1", "AI 4"])).toBe("AI 5");
    expect(clientIdForToken("abcdef0123456789")).toBe("ai-abcdef012345");
    expect(clientIdForToken(null)).toBe("ai-page");
  });

  it("builds one URI and one text carrying endpoints, token, identity, permission and expiry", () => {
    const connection: AiConnection = {
      mode: "joined",
      label: "AI 2",
      token: "srm_secret",
      tokenId: "tok-2",
      clientId: "ai-tok-2",
      clientName: "AI 2",
      endpoint: GROUP_ENDPOINT,
      altEndpoint: "http://100.85.163.159:7737/mcp/all",
      temporary: false,
      expiresAtMs: null,
      allowDestructive: true,
      localGenerated: false
    };
    const uri = connectionUri(connection);
    expect(uri.startsWith("summrise://connect?")).toBe(true);
    const query = new URLSearchParams(uri.slice("summrise://connect?".length));
    expect(query.get("endpoint")).toBe(GROUP_ENDPOINT);
    expect(query.get("alt")).toBe("http://100.85.163.159:7737/mcp/all");
    expect(query.get("token")).toBe("srm_secret");
    expect(query.get("client_id")).toBe("ai-tok-2");
    expect(query.get("client_name")).toBe("AI 2");
    expect(query.get("permission")).toBe("operate");
    expect(query.get("scope")).toBe("this_machine");
    expect(query.get("expires_at_ms")).toBeNull();
    expect(connectionQrPayload(connection)).toBe(uri);
    const text = connectionText(connection);
    expect(text.startsWith(uri)).toBe(true);
    expect(text).toContain("alt endpoint / 备用地址: http://100.85.163.159:7737/mcp/all");
    expect(text).toContain("token / 令牌: srm_secret");
    expect(text).toContain("client id / 客户端 ID: ai-tok-2");
    expect(text).toContain("permission / 权限: may view and operate this computer");
    expect(text).toContain("expiry / 期限: until disconnected");
  });

  it("merges active tokens with clients and keeps a pending waiting row", () => {
    const token = (id: string, name: string, devices: string[], expiresMs: number | null = null): HostlessToken => ({
      id,
      name,
      kind: "fleet",
      deviceIds: devices,
      tools: [],
      toolCount: 0,
      missingTools: [],
      extraTools: [],
      scopeStale: false,
      allowDestructive: true,
      createdMs: null,
      expiresMs,
      issuer: null,
      epoch: 2,
      revoked: false,
      revokedMs: null,
      lastUsedTracked: false
    });
    const client = (id: string, label: string, connected: boolean): AccessClient => ({
      clientKey: `token:${id}`,
      credentialKind: "fleet_token",
      credentialId: id,
      label,
      client: null,
      connected,
      profile: "core",
      lastSeenMs: null,
      recentTask: null
    });
    const pending: AiConnection = {
      mode: "joined",
      label: "AI 2",
      token: "srm_pending",
      tokenId: "tok-pending",
      clientId: "ai-tok-pending",
      clientName: "AI 2",
      endpoint: GROUP_ENDPOINT,
      altEndpoint: null,
      temporary: false,
      expiresAtMs: null,
      allowDestructive: true,
      localGenerated: false
    };
    const rows = buildAiRows({
      clients: [client("tok-a", "DeepSeek Harness", true), client("tok-other-only", "Other", false)],
      tokens: [token("tok-a", "DeepSeek Harness", [THIS_ID, OTHER_ID]), token("tok-expired", "Expired", [THIS_ID], 1), token("tok-other", "Elsewhere", [OTHER_ID])],
      thisId: THIS_ID,
      joined: true,
      localGenerated: false,
      pending: [pending],
      nowMs: Date.now()
    });
    expect(rows.map((row) => row.label)).toContain("DeepSeek Harness");
    expect(rows.map((row) => row.label)).toContain("Other");
    expect(rows.map((row) => row.label)).toContain("AI 2");
    expect(rows.map((row) => row.label)).not.toContain("Expired");
    expect(rows.map((row) => row.label)).not.toContain("Elsewhere");
    expect(rows.find((row) => row.label === "DeepSeek Harness")?.deviceCount).toBe(2);
    expect(rows.find((row) => row.label === "AI 2")?.waiting).toBe(true);
    expect(rows.find((row) => row.label === "Other")?.expiryKnown).toBe(false);
  });
});
