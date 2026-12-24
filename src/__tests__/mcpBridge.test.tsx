import "@testing-library/jest-dom/vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import { I18nProvider } from "../i18n";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn(async () => "0.0.0") }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
    getCurrentWindow: () => ({
        listen: async () => () => {},
        onResized: async () => () => {},
        isMinimized: async () => false,
    }),
}));

let request: (event: { payload: unknown }) => Promise<void>;
let store: Map<string, string>;
let nextId = 0;

const replies = () => vi.mocked(invoke).mock.calls.filter(([c]) => c === "mcp_ui_reply");

async function ask(action: string, params: object = {}) {
    const id = ++nextId;
    await act(async () => {
        await request({ payload: { id, action, params } });
    });
    const mine = replies().filter(([, a]: any) => a.id === id);
    expect(mine).toHaveLength(1);
    return (mine[0][1] as any).result;
}

beforeEach(async () => {
    window.matchMedia = vi.fn(() => ({ matches: true, addEventListener() {}, removeEventListener() {} })) as any;
    Element.prototype.scrollTo = () => {};
    // Vitest can hand App's concurrent `await import(core)` the real module; keep that one quiet.
    (window as any).__TAURI_INTERNALS__ = { invoke: async () => ({}) };
    store = new Map([["scrcpy_config", JSON.stringify({ bitrate: 12 })]]);
    vi.stubGlobal("localStorage", {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => store.set(k, v),
        removeItem: (k: string) => store.delete(k),
        length: 0,
    });
    vi.mocked(listen).mockImplementation(async (event, handler: any) => {
        if (event === "mcp-ui-request") request = handler;
        return () => {};
    });
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (command: string) => {
        if (command === "get_devices") return { devices: ["R5CT1"], deviceModels: {} };
        if (command === "get_videos_dir") return "/videos";
        if (command === "check_scrcpy") return { found: true, message: "ok" };
        if (command === "emu_overview") return { sdkPath: null, avds: [], images: [], problems: [] };
        return {};
    });
    render(
        <I18nProvider initialLocale="en">
            <App />
        </I18nProvider>,
    );
    // Initialised and devices listed before any ask(): act() holds back effects until the request returns.
    await waitFor(() => expect(store.get("scrcpy_config")).toContain("/videos"));
    await screen.findByText("R5CT1");
});
afterEach(() => {
    vi.useRealTimers();
    cleanup();
    document.documentElement.removeAttribute("dir");
});

describe("MCP bridge", () => {
    it("applies settings everywhere and replies with them; get_state then sees them", async () => {
        const set = await ask("set_settings", {
            settings: {
                fps: 30,
                renderDriver: "auto",
                theme: "emerald",
                colorMode: "light",
                shortcutModifier: "Ctrl",
                locale: "fr",
                nonsense: 1,
                device: "other",
            },
        });
        expect(set.ok).toBe(true);
        expect(set.data).toMatchObject({
            bitrate: 12,
            fps: 30,
            theme: "emerald",
            colorMode: "light",
            shortcutModifier: "Ctrl",
            locale: "fr",
        });
        expect(set.data).not.toHaveProperty("nonsense");
        expect(set.data.device).not.toBe("other");
        expect(screen.getByText("Ctrl + R")).toBeInTheDocument();
        expect(document.documentElement).toHaveAttribute("data-theme", "emerald");
        expect(document.documentElement).toHaveAttribute("lang", "fr");
        expect(JSON.parse(store.get("scrcpy_config")!)).toMatchObject({ fps: 30, bitrate: 12 });
        expect(store.get("scrcpy_shortcut_modifier")).toBe("Ctrl");

        const state = await ask("get_state");
        expect(state.data.settings).toMatchObject({ fps: 30, theme: "emerald", locale: "fr" });
        expect(state.data.devices).toEqual(["R5CT1"]);
    });

    it("starts a session with overrides that are not persisted", async () => {
        const reply = await ask("start_session", { overrides: { bitrate: 2 } });
        expect(reply).toEqual({ ok: true, data: { device: "R5CT1" } });
        expect(invoke).toHaveBeenCalledWith("run_scrcpy", {
            config: expect.objectContaining({ bitrate: 2, device: "R5CT1", shortcutMod: "Alt" }),
        });
        expect((await ask("get_state")).data.settings.bitrate).toBe(12);
    });

    const setRunning = (running: boolean) => {
        const status = vi.mocked(listen).mock.calls.filter(([e]) => e === "scrcpy-status").pop()![1] as any;
        act(() => status({ payload: { device: "R5CT1", running } }));
    };
    const runs = () => vi.mocked(invoke).mock.calls.filter(([c]) => c === "run_scrcpy");
    const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
    // Unlike ask(), returns before the reply, so status events can render while the request waits.
    const send = async (action: string) => {
        const id = ++nextId;
        await act(async () => void request({ payload: { id, action, params: {} } }));
        return () => (replies().find(([, a]: any) => a.id === id)?.[1] as any)?.result;
    };

    it("start_session right after stop_session waits for the stopped status event", async () => {
        setRunning(true);
        vi.useFakeTimers();
        expect((await ask("stop_session")).ok).toBe(true);
        const reply = await send("start_session");
        await wait(200);
        expect(reply()).toBeUndefined();
        expect(runs()).toHaveLength(0);
        setRunning(false);
        await wait(50);
        expect(reply()).toEqual({ ok: true, data: { device: "R5CT1" } });
        expect(runs()).toHaveLength(1);
    });

    it("start_session refuses a session that is still running after 2 s", async () => {
        await ask("start_session");
        setRunning(true);
        vi.useFakeTimers();
        const reply = await send("start_session");
        await wait(1950);
        expect(reply()).toBeUndefined();
        await wait(50);
        expect(reply()).toEqual({ ok: false, error: "session already running on R5CT1" });
        expect(runs()).toHaveLength(1);
    });

    it("replies with errors", async () => {
        expect(await ask("nope")).toEqual({ ok: false, error: "unknown action: nope" });
        expect(await ask("select_device", { device: "ghost" })).toEqual({ ok: false, error: "unknown device: ghost" });
        const invoked = vi.mocked(invoke).getMockImplementation()!;
        vi.mocked(invoke).mockImplementation(async (command: string, args?: any) => {
            if (command === "run_scrcpy") throw "boom";
            return invoked(command, args);
        });
        expect(await ask("start_session")).toEqual({ ok: false, error: "boom" });
    });
});
