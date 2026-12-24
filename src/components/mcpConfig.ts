export type McpClientKind = "claude" | "codex" | "vscode" | "generic";

const SERVER = "scrcpy-gui";

/** The snippet a user pastes into an MCP client to reach this app's server. */
export function buildMcpConfig(client: McpClientKind, url: string, token: string): string {
    const auth = `Bearer ${token}`;
    const json = (value: unknown) => JSON.stringify(value, null, 2);
    switch (client) {
        case "claude":
            return `claude mcp add --transport http --scope user ${SERVER} ${url} --header "Authorization: ${auth}"`;
        case "codex":
            return `[mcp_servers.scrcpy_gui]\nurl = "${url}"\nhttp_headers = { "Authorization" = "${auth}" }`;
        case "vscode":
            return json({ servers: { [SERVER]: { type: "http", url, headers: { Authorization: auth } } } });
        case "generic":
            // ${AUTH_HEADER} is literal: mcp-remote expands it, which avoids spaces in npx arguments.
            return json({
                mcpServers: {
                    [SERVER]: {
                        command: "npx",
                        args: ["-y", "mcp-remote", url, "--header", "Authorization:${AUTH_HEADER}"],
                        env: { AUTH_HEADER: auth },
                    },
                },
            });
    }
}
