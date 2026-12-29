import "@testing-library/jest-dom/vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import McpPanel, { type McpStatus } from "../McpPanel";
import { buildMcpConfig } from "../mcpConfig";
import { en } from "../../i18n/locales/en";
import { fr } from "../../i18n/locales/fr";
import { es } from "../../i18n/locales/es";
import { ptBR } from "../../i18n/locales/pt-BR";
import { ru } from "../../i18n/locales/ru";
import { id } from "../../i18n/locales/id";
import { zhCN } from "../../i18n/locales/zh-CN";
import { zhTW } from "../../i18n/locales/zh-TW";
import { ar } from "../../i18n/locales/ar";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const URL = "http://127.0.0.1:7820/mcp";
const status: McpStatus = {
    enabled: true,
    running: true,
    port: 7820,
    url: URL,
    token: "tok123",
    allowDestructive: false,
    allowPhysical: false,
    clients: [],
    error: null,
};

let emit: (payload: McpStatus) => void;
const writeText = vi.fn(async () => {});

beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async () => status);
    vi.mocked(listen).mockImplementation(async (_event, handler: any) => {
        emit = (payload) => handler({ payload });
        return () => {};
    });
    writeText.mockClear();
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
});
afterEach(cleanup);

const panel = async () => {
    render(<McpPanel />);
    await screen.findByText("127.0.0.1:7820");
};
const openSettings = () => {
    const gear = screen.getByRole("button", { name: "Open MCP Server settings" });
    gear.focus();
    fireEvent.click(gear);
    return gear;
};
const configured = () => vi.mocked(invoke).mock.calls.filter(([c]) => c === "mcp_configure");

describe("McpPanel", () => {
    it("renders the status from mcp_status, with no token on the card", async () => {
        await panel();
        expect(invoke).toHaveBeenCalledWith("mcp_status");
        expect(screen.getByText("No clients connected")).toBeInTheDocument();
        expect(screen.queryByLabelText("Access token")).not.toBeInTheDocument();
        expect(screen.queryByDisplayValue("tok123")).not.toBeInTheDocument();
        openSettings();
        expect(screen.getByLabelText("Endpoint URL")).toHaveValue(URL);
        expect(screen.getByLabelText("Access token")).toHaveAttribute("type", "password");
        fireEvent.click(screen.getByRole("button", { name: "Show token" }));
        expect(screen.getByLabelText("Access token")).toHaveAttribute("type", "text");
    });

    it("opens the settings from the gear and closes on Escape or the overlay, returning focus", async () => {
        await panel();
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
        const gear = openSettings();
        const dialog = screen.getByRole("dialog", { name: "MCP Server settings" });
        expect(dialog).toContainElement(document.activeElement as HTMLElement);
        fireEvent.keyDown(document, { key: "Escape" });
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
        expect(gear).toHaveFocus();
        openSettings();
        fireEvent.click(screen.getByTestId("mcp-overlay"));
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });

    it("sends each switch to mcp_configure", async () => {
        await panel();
        fireEvent.click(screen.getByRole("switch", { name: "Enable MCP Server" }));
        openSettings();
        fireEvent.click(screen.getByRole("switch", { name: "Allow destructive operations" }));
        fireEvent.click(screen.getByRole("switch", { name: "Allow physical devices" }));
        await waitFor(() => expect(configured()).toHaveLength(3));
        expect(configured().map(([, args]) => args)).toEqual([
            { enabled: false },
            { allowDestructive: true },
            { allowPhysical: true },
        ]);
    });

    it("does not send an invalid port", async () => {
        await panel();
        openSettings();
        const port = screen.getByLabelText("Port");
        for (const value of ["80", "70000", "", "2000.5"]) {
            fireEvent.change(port, { target: { value } });
            fireEvent.blur(port);
            expect(screen.getByText(en.mcp.invalidPort)).toBeInTheDocument();
        }
        expect(configured()).toHaveLength(0);
        fireEvent.change(port, { target: { value: "9000" } });
        fireEvent.keyDown(port, { key: "Enter" });
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("mcp_configure", { port: 9000 }));
    });

    it("regenerates the token only after confirmation, and Escape closes the confirmation first", async () => {
        await panel();
        openSettings();
        fireEvent.click(screen.getByRole("button", { name: "Regenerate" }));
        fireEvent.keyDown(document, { key: "Escape" });
        expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
        expect(screen.getByRole("dialog")).toBeInTheDocument();
        expect(invoke).not.toHaveBeenCalledWith("mcp_regenerate_token", undefined);
        fireEvent.click(screen.getByRole("button", { name: "Regenerate" }));
        fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Regenerate" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("mcp_regenerate_token", undefined));
    });

    it("updates the client list and error from an mcp-status event", async () => {
        await panel();
        act(() => emit({ ...status, clients: [{ name: "claude-code", version: "2.0", lastSeen: 1, requests: 3 }] }));
        expect(screen.getByText("Clients (1): claude-code 2.0")).toHaveAttribute(
            "title",
            "Clients (1): claude-code 2.0",
        );
        act(() => emit({ ...status, running: false, error: "port in use" }));
        expect(screen.getByRole("alert")).toHaveTextContent("port in use");
    });

    it("copies the snippet for the chosen client, and says when it cannot", async () => {
        await panel();
        fireEvent.change(screen.getByRole("combobox", { name: "Copy MCP Configuration" }), {
            target: { value: "codex" },
        });
        fireEvent.click(screen.getByRole("button", { name: "Copy" }));
        expect(await screen.findByText("Copied")).toBeInTheDocument();
        expect(writeText).toHaveBeenCalledWith(buildMcpConfig("codex", URL, "tok123"));
        writeText.mockRejectedValueOnce(new Error("denied"));
        fireEvent.click(screen.getByRole("button", { name: "Copy" }));
        expect(await screen.findByText(en.mcp.copyFailed)).toBeInTheDocument();
    });
});

describe("buildMcpConfig", () => {
    const args = [URL, "tok123"] as const;

    it("writes the Claude Code command and the Codex table", () => {
        expect(buildMcpConfig("claude", ...args)).toBe(
            `claude mcp add --transport http --scope user scrcpy-gui ${URL} --header "Authorization: Bearer tok123"`,
        );
        expect(buildMcpConfig("codex", ...args)).toBe(
            `[mcp_servers.scrcpy_gui]\nurl = "${URL}"\nhttp_headers = { "Authorization" = "Bearer tok123" }`,
        );
    });

    it("writes parseable JSON for VS Code and generic clients", () => {
        expect(JSON.parse(buildMcpConfig("vscode", ...args))).toEqual({
            servers: { "scrcpy-gui": { type: "http", url: URL, headers: { Authorization: "Bearer tok123" } } },
        });
        expect(JSON.parse(buildMcpConfig("generic", ...args))).toEqual({
            mcpServers: {
                "scrcpy-gui": {
                    command: "npx",
                    args: ["-y", "mcp-remote", URL, "--header", "Authorization:${AUTH_HEADER}"],
                    env: { AUTH_HEADER: "Bearer tok123" },
                },
            },
        });
    });
});

describe("mcp translations", () => {
    const placeholders = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort();

    it.each(Object.entries({ fr, es, ptBR, ru, id, zhCN, zhTW, ar }))("%s has every key", (_name, locale) => {
        expect(Object.keys(locale.mcp).sort()).toEqual(Object.keys(en.mcp).sort());
        for (const [key, english] of Object.entries(en.mcp)) {
            const value = locale.mcp[key as keyof typeof en.mcp];
            expect(value, key).toBeTruthy();
            expect(placeholders(value), key).toEqual(placeholders(english));
        }
    });
});
