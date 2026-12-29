import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { mapRendererSelection } from "../components/ControlPanel/rendererOptions";
import type { Locale } from "../i18n";
import type { ScrcpyConfig, useScrcpy } from "./useScrcpy";

type BridgeContext = ReturnType<typeof useScrcpy> & {
    locale: Locale;
    setLocale: (locale: Locale) => void;
    handleStart: (serial?: string, overrides?: Partial<ScrcpyConfig>) => Promise<string | undefined>;
    handleStop: (serial?: string) => Promise<string | undefined>;
    applyScrcpyPath: (path?: string) => void;
};

// The config keys an agent may set. `device` follows the selected device, window
// positions are resolved at launch, and `shortcutMod` is `shortcutModifier`.
const SETTABLE: Record<Exclude<keyof ScrcpyConfig, "device" | "windowX" | "windowY" | "shortcutMod">, true> = {
    sessionMode: true,
    bitrate: true,
    fps: true,
    stayAwake: true,
    turnOff: true,
    audioEnabled: true,
    audioCodec: true,
    alwaysOnTop: true,
    fullscreen: true,
    borderless: true,
    record: true,
    recordPath: true,
    scrcpyPath: true,
    otgPure: true,
    cameraFacing: true,
    cameraId: true,
    codec: true,
    cameraAr: true,
    cameraHighSpeed: true,
    vdWidth: true,
    vdHeight: true,
    vdDpi: true,
    rotation: true,
    res: true,
    aspectRatioLock: true,
    hidKeyboard: true,
    hidMouse: true,
    renderDriver: true,
    flexDisplay: true,
    cameraTorch: true,
    cameraZoom: true,
    backgroundColor: true,
    keepActive: true,
    vsync: true,
    rememberWindowPosition: true,
    ignoreVideoEncoderConstraints: true,
};

function configPatch(input: Record<string, unknown>): Partial<ScrcpyConfig> {
    const patch: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(input)) {
        if (!Object.prototype.hasOwnProperty.call(SETTABLE, key)) continue;
        // null means "auto"/default, which the config spells as undefined.
        if (key === "renderDriver") patch[key] = mapRendererSelection(String(value ?? "auto"));
        else if (key === "scrcpyPath") patch[key] = value || undefined;
        else patch[key] = value ?? undefined;
    }
    return patch;
}

const settingsOf = (app: BridgeContext) => ({
    ...app.config,
    theme: app.theme,
    colorMode: app.colorMode,
    locale: app.locale,
    shortcutModifier: app.shortcutModifier,
});

async function perform(ref: { current: BridgeContext }, action: string, params: any): Promise<unknown> {
    const app = ref.current;
    switch (action) {
        case "get_state":
            return {
                settings: settingsOf(app),
                activeDevice: app.activeDevice,
                devices: app.devices,
                runningDevices: app.runningDevices,
                logs: app.logs,
                scrcpyStatus: app.scrcpyStatus,
            };
        case "set_settings": {
            const { theme, colorMode, locale, shortcutModifier, ...rest } = params.settings ?? {};
            const patch = configPatch(rest);
            const { scrcpyPath, ...plain } = patch;
            // Rendered before returning, so the reply carries the new settings.
            flushSync(() => {
                app.setConfig((prev) => ({ ...prev, ...plain }));
                if ("scrcpyPath" in patch) app.applyScrcpyPath(scrcpyPath);
                if (theme) app.setTheme(theme);
                if (colorMode) app.setColorMode(colorMode);
                if (locale) app.setLocale(locale);
                if (shortcutModifier) app.setShortcutModifier(shortcutModifier);
            });
            return settingsOf(ref.current);
        }
        case "select_device":
            if (!app.devices.includes(params.device)) throw new Error(`unknown device: ${params.device}`);
            flushSync(() => app.setActiveDevice(params.device));
            return { activeDevice: params.device };
        case "start_session": {
            const device: string = params.device || app.activeDevice;
            if (!device) throw new Error("no device selected");
            // The Start button is not offered for a running device: a second mirror would be spawned.
            // A just-stopped session stays listed until its monitor reports it, so give that up to 2 s.
            for (let i = 0; i < 40 && ref.current.runningDevices.includes(device); i++) {
                await new Promise((r) => setTimeout(r, 50));
            }
            if (ref.current.runningDevices.includes(device)) throw new Error(`session already running on ${device}`);
            const { shortcutModifier, ...rest } = params.overrides ?? {};
            // ref.current, not `app`: the wait may have outlived that render.
            const error = await ref.current.handleStart(device, {
                ...configPatch(rest),
                ...(shortcutModifier && { shortcutMod: shortcutModifier }),
            });
            if (error) throw new Error(error);
            return { device };
        }
        case "stop_session": {
            const device: string = params.device || app.activeDevice;
            if (!device) throw new Error("no device selected");
            const error = await app.handleStop(device);
            if (error) throw new Error(error);
            return { device };
        }
        case "clear_logs":
            app.clearLogs();
            return null;
        default:
            throw new Error(`unknown action: ${action}`);
    }
}

/** Answers the MCP server's `mcp-ui-request` events, exactly once each. */
export function useMcpBridge(context: BridgeContext) {
    // The listener subscribes once, so it reads the app through a ref.
    const ref = useRef(context);
    useLayoutEffect(() => {
        ref.current = context;
    });

    // Requests wait here until the saved settings are loaded.
    const [ready] = useState(() => {
        let resolve!: () => void;
        const promise = new Promise<void>((r) => (resolve = r));
        return { promise, resolve };
    });
    useEffect(() => {
        if (context.isInitialized) ready.resolve();
    }, [context.isInitialized]);

    useEffect(() => {
        let cancelled = false;
        const unlisten = listen<{ id: number; action: string; params: any }>("mcp-ui-request", async ({ payload }) => {
            if (cancelled) return;
            let result: { ok: true; data: unknown } | { ok: false; error: string };
            try {
                await ready.promise;
                result = { ok: true, data: await perform(ref, payload.action, payload.params ?? {}) };
            } catch (e) {
                result = { ok: false, error: e instanceof Error ? e.message : String(e) };
            }
            try {
                await invoke("mcp_ui_reply", { id: payload.id, result });
            } catch (e) {
                console.error("Failed to reply to the MCP server:", e);
            }
        });
        return () => {
            cancelled = true;
            void unlisten.then((f) => f());
        };
    }, []);
}
