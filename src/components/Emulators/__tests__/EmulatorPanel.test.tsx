import "@testing-library/jest-dom/vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import EmulatorPanel from "../EmulatorPanel";
import { en } from "../../../i18n/locales/en";
import { fr } from "../../../i18n/locales/fr";
import { es } from "../../../i18n/locales/es";
import { ptBR } from "../../../i18n/locales/pt-BR";
import { ru } from "../../../i18n/locales/ru";
import { id } from "../../../i18n/locales/id";
import { zhCN } from "../../../i18n/locales/zh-CN";
import { zhTW } from "../../../i18n/locales/zh-TW";
import { ar } from "../../../i18n/locales/ar";
import type { Avd, Overview } from "../../../hooks/useEmulators";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const avd = (name: string, over: Partial<Avd> = {}): Avd => ({
    name,
    state: "stopped",
    mode: null,
    serial: null,
    adbPort: null,
    pid: null,
    androidVersion: "15",
    apiLevel: "35",
    abi: "x86_64",
    tag: "google_apis",
    path: `/avd/${name}.avd`,
    imagePackage: "system-images;android-35;google_apis;x86_64",
    imageInstalled: true,
    quickBootReady: false,
    optimized: false,
    maestroArgs: null,
    config: { ramMb: 2048, cores: 4, width: 1080, height: 2400, density: 420, storageMb: 6144, gpu: "auto" },
    ...over,
});
const running = avd("phone_a", { state: "running", mode: "headless", serial: "emulator-5580" });
const overview = (over: Partial<Overview> = {}): Overview => ({
    sdkPath: "/sdk",
    avdHome: "/avd",
    avds: [running, avd("phone_b")],
    images: [],
    problems: [],
    ...over,
});

const calls = (command: string) => vi.mocked(invoke).mock.calls.filter(([c]) => c === command);
const handlers: Record<string, (args: any) => unknown> = {};
let data: Overview;

beforeEach(() => {
    data = overview();
    for (const k of Object.keys(handlers)) delete handlers[k];
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (command: string, args?: any) =>
        command === "emu_overview" ? data : handlers[command]?.(args),
    );
});
afterEach(cleanup);

const onOpenScreen = vi.fn();
const onError = vi.fn();
const panel = () => render(<EmulatorPanel onOpenScreen={onOpenScreen} onError={onError} />);
const openManager = async () => {
    panel();
    await screen.findByText("phone_b");
    fireEvent.click(screen.getByRole("button", { name: "Manage" }));
    return screen.getByRole("dialog");
};
const confirm = (label: string) =>
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: label }));

describe("EmulatorPanel", () => {
    it("shows each AVD with its state in text", async () => {
        panel();
        expect(await screen.findByText("phone_a")).toBeInTheDocument();
        expect(screen.getByText("emulator-5580").closest("p")).toHaveTextContent("Running · emulator-5580");
        expect(screen.getByText("Stopped")).toBeInTheDocument();
    });

    it.each([
        ["no SDK", overview({ sdkPath: null, avds: [] }), en.emulators.noSdk],
        ["no AVDs", overview({ avds: [] }), en.emulators.noAvds],
    ])("shows the empty state for %s", async (_name, state, text) => {
        data = state;
        panel();
        expect(await screen.findByText(text)).toBeInTheDocument();
    });

    it("starts and restarts without offering or sending a mode", async () => {
        panel();
        fireEvent.click(await screen.findByRole("button", { name: "Start phone_b" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_start", { name: "phone_b", cold: false }));
        fireEvent.click(screen.getByRole("button", { name: "Restart phone_a" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_restart", { name: "phone_a", cold: false }));
        expect(screen.queryByRole("group", { name: "Startup mode" })).not.toBeInTheDocument();
    });

    it("labels only an emulator that has a window", async () => {
        data = overview({ avds: [running, avd("phone_w", { state: "running", mode: "windowed" })] });
        panel();
        await screen.findByText("phone_w");
        expect(screen.getAllByText(/window/)).toHaveLength(1);
        expect(screen.queryByText(/headless/)).not.toBeInTheDocument();
    });

    it("reports a failed action", async () => {
        handlers.emu_stop = () => Promise.reject("boom");
        panel();
        fireEvent.click(await screen.findByRole("button", { name: "Stop phone_a" }));
        await waitFor(() => expect(onError).toHaveBeenCalledWith("phone_a failed", "boom"));
    });

    it("passes the serial to Open Screen", async () => {
        panel();
        fireEvent.click(await screen.findByRole("button", { name: "Open Screen phone_a" }));
        expect(onOpenScreen).toHaveBeenCalledWith("emulator-5580");
    });
});

describe("EmulatorManager", () => {
    it("invokes nothing for Delete until confirmed, and says a backup is kept", async () => {
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
        expect(calls("emu_delete")).toHaveLength(0);
        expect(screen.getByRole("alertdialog")).toHaveTextContent("A backup is kept in the Backups tab");
        confirm("Cancel");
        expect(calls("emu_delete")).toHaveLength(0);
        fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
        confirm("Delete");
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_delete", { name: "phone_b" }));
    });

    it("disables actions that need a stopped AVD, and switches Optimize on a running one", async () => {
        const dialog = await openManager();
        expect(within(dialog).getByRole("button", { name: "Wipe Data" })).toBeDisabled();
        expect(within(dialog).getByText(en.emulators.stopFirst)).toBeInTheDocument();
        const toggle = within(dialog).getByRole("switch", { name: "Optimize" });
        expect(toggle).toHaveAttribute("aria-checked", "false");
        data = overview({ avds: [{ ...running, optimized: true }] });
        fireEvent.click(toggle);
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_optimize", { name: "phone_a", on: true }));
        await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
        await waitFor(() => expect(toggle).toBeEnabled());
        fireEvent.click(toggle);
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_optimize", { name: "phone_a", on: false }));
    });

    it("closes on Escape, the confirmation first", async () => {
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.click(within(dialog).getByRole("button", { name: "Wipe Data" }));
        fireEvent.keyDown(document, { key: "Escape" });
        expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
        expect(screen.getByRole("dialog")).toBeInTheDocument();
        fireEvent.keyDown(document, { key: "Escape" });
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
        expect(calls("emu_wipe")).toHaveLength(0);
    });

    it.each(["4096", "8192"])("confirms before changing the storage size to %s MB", async (size) => {
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.change(within(dialog).getByLabelText("Storage (MB)"), { target: { value: size } });
        fireEvent.click(within(dialog).getByRole("button", { name: "Save changes" }));
        expect(screen.getByRole("alertdialog")).toBeInTheDocument();
        expect(calls("emu_edit")).toHaveLength(0);
        confirm("Erase and save");
        await waitFor(() =>
            expect(invoke).toHaveBeenCalledWith("emu_edit", {
                name: "phone_b",
                config: { storageMb: Number(size) },
                image: null,
                confirmed: true,
            }),
        );
    });

    it("saves a RAM-only change without the erase dialog", async () => {
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.change(within(dialog).getByLabelText("RAM (MB)"), { target: { value: "3072" } });
        fireEvent.click(within(dialog).getByRole("button", { name: "Save changes" }));
        await waitFor(() => expect(calls("emu_edit")).toHaveLength(1));
        expect(calls("emu_edit")[0][1]).toMatchObject({ confirmed: false, config: { ramMb: 3072 } });
        expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    });

    it("retries an edit with confirmed=true when the backend asks for it", async () => {
        handlers.emu_edit = ({ confirmed }) =>
            confirmed ? null : Promise.reject("needs_confirmation: data will be erased");
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.change(within(dialog).getByLabelText("RAM (MB)"), { target: { value: "3072" } });
        fireEvent.click(within(dialog).getByRole("button", { name: "Save changes" }));
        await screen.findByRole("alertdialog");
        confirm("Erase and save");
        await waitFor(() => expect(calls("emu_edit")).toHaveLength(2));
        expect(calls("emu_edit")[1][1]).toMatchObject({ confirmed: true, config: { ramMb: 3072 } });
    });

    it("shows other errors that mention confirmation as errors, without any prefix", async () => {
        handlers.emu_edit = () => Promise.reject("could not confirm the image; pass --yes");
        handlers.emu_wipe = () => Promise.reject("needs_confirmation: data will be erased");
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.change(within(dialog).getByLabelText("RAM (MB)"), { target: { value: "3072" } });
        fireEvent.click(within(dialog).getByRole("button", { name: "Save changes" }));
        expect(await screen.findByRole("alertdialog")).toHaveTextContent("could not confirm the image");
        expect(screen.queryByRole("button", { name: "Erase and save" })).not.toBeInTheDocument();
        confirm("OK");
        fireEvent.click(within(dialog).getByRole("button", { name: "Wipe Data" }));
        confirm("Wipe Data");
        expect(await screen.findByText("data will be erased")).toBeInTheDocument();
        expect(screen.queryByText(/needs_confirmation/)).not.toBeInTheDocument();
    });

    it("reloads the snapshot list after a command on the AVD finishes", async () => {
        let list = [{ name: "s1", sizeMb: 10, modified: "2026-01-02T03:04:05Z" }];
        handlers.emu_snapshots = () => list;
        handlers.emu_wipe = () => {
            list = [];
        };
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.click(within(dialog).getByRole("button", { name: "Snapshots" }));
        expect(await within(dialog).findByText("s1")).toBeInTheDocument();
        fireEvent.click(within(dialog).getByRole("button", { name: "Wipe Data" }));
        confirm("Wipe Data");
        expect(await within(dialog).findByText(en.emulators.noSnapshots)).toBeInTheDocument();
    });

    it("tells the user the old name may still be used after a rename", async () => {
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: /phone_b/ }));
        fireEvent.click(within(dialog).getByRole("button", { name: "Rename" }));
        fireEvent.change(within(dialog).getByLabelText("New name"), { target: { value: "../x" } });
        expect(within(dialog).getByText(en.emulators.invalidName)).toBeInTheDocument();
        fireEvent.change(within(dialog).getByLabelText("New name"), { target: { value: "phone_c" } });
        fireEvent.submit(within(dialog).getByLabelText("New name").closest("form")!);
        expect(await screen.findByRole("alertdialog")).toHaveTextContent("still accept the old name");
        expect(invoke).toHaveBeenCalledWith("emu_rename", { name: "phone_b", newName: "phone_c" });
    });

    it("warns that restoring a snapshot restarts a running AVD", async () => {
        handlers.emu_snapshots = () => [{ name: "s1", sizeMb: 10, modified: "2026-01-02T03:04:05Z" }];
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: "Snapshots" }));
        fireEvent.click(await within(dialog).findByRole("button", { name: "Restore s1" }));
        expect(screen.getByRole("alertdialog")).toHaveTextContent(en.emulators.snapshotRestartNote);
        expect(calls("emu_snapshot_restore")).toHaveLength(0);
    });

    it("restores and permanently deletes backups only after confirmation", async () => {
        handlers.emu_backups = () => [
            { id: "b1", avd: "gone", operation: "delete", created: "2026-01-02T03:04:05Z", sizeMb: 900 },
            { id: "b2", avd: "phone_a", operation: "snapshot-restore", created: "2026-01-02T03:04:05Z", sizeMb: 5 },
        ];
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: "Backups" }));
        const restore = await within(dialog).findByRole("button", { name: /^Restore gone/ });
        expect(within(dialog).getByRole("button", { name: /^Restore phone_a/ })).toBeDisabled();
        fireEvent.click(restore);
        expect(calls("emu_backup_restore")).toHaveLength(0);
        confirm("Restore");
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_backup_restore", { id: "b1" }));
        await waitFor(() => expect(within(dialog).getByRole("button", { name: /^Delete gone/ })).toBeEnabled());
        fireEvent.click(within(dialog).getByRole("button", { name: /^Delete gone/ }));
        expect(screen.getByRole("alertdialog")).toHaveTextContent("cannot be undone");
        expect(calls("emu_backup_delete")).toHaveLength(0);
        confirm("Delete");
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_backup_delete", { id: "b1" }));
    });

    it("installs an image only after confirmation", async () => {
        const image = { package: "system-images;android-34;default;x86_64", tagDisplay: "AOSP", abi: "x86_64" };
        handlers.emu_available_images = () => [{ ...image, apiLevel: "34", androidVersion: "14", usedBy: [] }];
        const dialog = await openManager();
        fireEvent.click(within(dialog).getByRole("button", { name: "Images" }));
        fireEvent.click(within(dialog).getByRole("button", { name: "Show available images" }));
        fireEvent.click(await within(dialog).findByRole("button", { name: `Install ${image.package}` }));
        expect(calls("emu_image_install")).toHaveLength(0);
        confirm("Install");
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("emu_image_install", { package: image.package }));
    });
});

describe("emulators translations", () => {
    const paths = (node: object, prefix = ""): string[] =>
        Object.entries(node).flatMap(([k, v]) =>
            typeof v === "object" ? paths(v, `${prefix}${k}.`) : [`${prefix}${k}`],
        );
    const at = (node: any, path: string) => path.split(".").reduce((n, k) => n?.[k], node);
    const placeholders = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort();

    it.each(Object.entries({ fr, es, ptBR, ru, id, zhCN, zhTW, ar }))("%s has every key", (_name, locale) => {
        for (const path of paths(en.emulators)) {
            const value = at(locale.emulators, path);
            expect(value, path).toBeTruthy();
            expect(placeholders(value), path).toEqual(placeholders(at(en.emulators, path)));
        }
    });
});
