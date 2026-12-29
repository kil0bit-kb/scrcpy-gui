import "@testing-library/jest-dom/vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useScrcpy } from "../useScrcpy";
import Sidebar from "../../components/Sidebar";
import LogPanel from "../../components/LogPanel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

let devices: string[];
let emulatorNames: Record<string, string>;
let hook: ReturnType<typeof useScrcpy>;

function Hub() {
    hook = useScrcpy();
    return (
        <>
            <Sidebar
                devices={hook.devices}
                deviceFriendlyNames={hook.deviceFriendlyNames}
                runningDevices={[]}
                onRefresh={() => {}}
                onKillAdb={() => {}}
                selectedDevice=""
                onSelectDevice={() => {}}
                onPair={vi.fn()}
                onConnect={vi.fn()}
                onFilePush={() => {}}
            />
            <LogPanel logs={hook.logs} onClear={() => {}} />
        </>
    );
}
const poll = () => act(() => hook.refreshDevices(undefined, true));

beforeEach(() => {
    window.matchMedia = vi.fn(() => ({ matches: true, addEventListener() {}, removeEventListener() {} })) as any;
    Element.prototype.scrollTo = () => {};
    // Node's own (disabled) localStorage hides jsdom's here.
    vi.stubGlobal("localStorage", { getItem: () => null, setItem() {}, removeItem() {}, length: 0 });
    devices = ["emulator-5580", "R5CT1"];
    emulatorNames = { "emulator-5580": "Pixel_8_API_35" };
    vi.mocked(invoke).mockImplementation(async (command: string) => {
        if (command === "get_devices") return { devices, emulatorNames, deviceModels: {} };
        if (command === "adb_shell") return { success: true, output: "Galaxy S23\nsamsung\nSM-S911B" };
        return {};
    });
});
afterEach(() => {
    cleanup();
    vi.useRealTimers();
});

describe("device names", () => {
    it("shows the AVD name as is, follows it on the same serial, and leaves phones alone", async () => {
        render(<Hub />);
        await poll();
        const row = screen.getByText("Pixel_8_API_35").closest("button")!;
        expect(row).toHaveAttribute("title", "emulator-5580");
        expect(await screen.findByText("Galaxy S23")).toBeInTheDocument();
        expect(screen.getByText("Galaxy S23").closest("button")).not.toHaveAttribute("title");
        const shelled = vi.mocked(invoke).mock.calls.filter(([c]) => c === "adb_shell");
        expect(shelled.map(([, a]: any) => a.device)).toEqual(["R5CT1"]);

        emulatorNames = { "emulator-5580": "Tablet_API_35" };
        await poll();
        expect(screen.getByText("Tablet_API_35")).toBeInTheDocument();
        expect(screen.queryByText("Pixel_8_API_35")).not.toBeInTheDocument();

        devices = ["R5CT1"];
        emulatorNames = {};
        await poll();
        await waitFor(() =>
            expect(screen.getByText("[SYSTEM] Device disconnected: Tablet_API_35 (emulator-5580)")).toBeInTheDocument(),
        );
        expect(screen.getByText("[SYSTEM] New device discovered: Pixel_8_API_35 (emulator-5580)")).toBeInTheDocument();
    });

    it("keeps each console line's own time", async () => {
        vi.useFakeTimers({ toFake: ["Date"] });
        vi.setSystemTime(new Date(2026, 0, 1, 10, 0, 0));
        const view = render(<LogPanel logs={["a"]} onClear={() => {}} />);
        vi.setSystemTime(new Date(2026, 0, 1, 10, 0, 7));
        view.rerender(<LogPanel logs={["a", "b"]} onClear={() => {}} />);
        expect(screen.getByText("a").previousSibling).toHaveTextContent("10:00:00");
        expect(screen.getByText("b").previousSibling).toHaveTextContent("10:00:07");
    });
});
