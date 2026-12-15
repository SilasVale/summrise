/**
 * The client blocks: one endpoint and one `<token>` placeholder per client.
 *
 * The placeholder is deliberate in the template: a configuration copied before a token exists must
 * not look usable. The mint result fills it with the real value (`CreatedToken`), which is the one
 * place a copied configuration is ready to paste.
 */
export const CLIENT_IDS = ["dsh", "claude", "codex", "cursor"] as const;
export type ClientId = (typeof CLIENT_IDS)[number];
export const CLIENT_LABELS: Record<ClientId, string> = {
  dsh: "DSH",
  claude: "Claude",
  codex: "Codex",
  cursor: "Cursor"
};

export function clientConfig(client: ClientId, url: string): string {
  if (client === "dsh") {
    return [
      "- id: mcp-summrise",
      "  name: '@deepseek-ai/dsh-mcp-client'",
      "  config:",
      "    serverName: summrise",
      "    transport: streamable-http",
      `    url: ${url}`,
      "    headers:",
      "      Authorization: Bearer <token>"
    ].join("\n");
  }
  if (client === "claude") {
    return `claude mcp add --transport http summrise ${url} \\
  --header "Authorization: Bearer <token>"`;
  }
  if (client === "codex") {
    return [
      `# set SUMMRISE_TOKEN = <token>`,
      "[mcp_servers.summrise]",
      `url = "${url}"`,
      'bearer_token_env_var = "SUMMRISE_TOKEN"'
    ].join("\n");
  }
  return JSON.stringify(
    {
      mcpServers: {
        summrise: { url, headers: { Authorization: "Bearer <token>" } }
      }
    },
    null,
    2
  );
}
