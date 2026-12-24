import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export type AvdState = "stopped" | "booting" | "running" | "unhealthy";
export type EmuMode = "headless" | "windowed";

export interface AvdConfig {
    ramMb: number | null;
    cores: number | null;
    width: number | null;
    height: number | null;
    density: number | null;
    storageMb: number | null;
    gpu: string | null;
}

export interface Avd {
    name: string;
    state: AvdState;
    mode: EmuMode | null;
    serial: string | null;
    adbPort: number | null;
    pid: number | null;
    androidVersion: string | null;
    apiLevel: string | null;
    abi: string | null;
    tag: string | null;
    path: string;
    imagePackage: string | null;
    imageInstalled: boolean;
    quickBootReady: boolean;
    optimized: boolean;
    maestroArgs: string[] | null;
    config: AvdConfig;
}

export interface SystemImage {
    package: string;
    apiLevel: string;
    androidVersion: string | null;
    tag: string;
    tagDisplay: string;
    abi: string;
    installed: boolean;
    path: string | null;
    sizeMb: number | null;
    usedBy: string[];
}

export interface Snapshot {
    name: string;
    sizeMb: number;
    modified: string;
}

export interface Backup {
    id: string;
    avd: string;
    operation: "delete" | "wipe" | "edit" | "image" | "snapshot-restore" | "snapshot-delete" | "backup-restore";
    created: string;
    sizeMb: number;
}

export interface Overview {
    sdkPath: string | null;
    avdHome: string;
    avds: Avd[];
    images: SystemImage[];
    problems: string[];
}

// The backend marks errors that only need a confirmation; the mark is never shown.
export const NEEDS_CONFIRMATION = "needs_confirmation: ";
export const errorText = (e: unknown) => String(e).replace(NEEDS_CONFIRMATION, "");

export function useEmulators(pollMs = 5000) {
    const [overview, setOverview] = useState<Overview | null>(null);
    const [loadError, setLoadError] = useState<string | null>(null);
    // Keyed by AVD name or image package; the value is the command in flight.
    const [busy, setBusy] = useState<Record<string, string>>({});
    const busyRef = useRef(new Set<string>());
    const inFlight = useRef<Promise<void> | null>(null);
    const again = useRef(false);

    // Never overlaps: a call made while one is running queues exactly one more.
    const refresh = useCallback((): Promise<void> => {
        if (inFlight.current) {
            again.current = true;
            return inFlight.current;
        }
        inFlight.current = (async () => {
            do {
                again.current = false;
                try {
                    const next = await invoke<Overview>("emu_overview");
                    setOverview(next);
                    setLoadError(null);
                } catch (e) {
                    setLoadError(String(e));
                }
            } while (again.current);
            inFlight.current = null;
        })();
        return inFlight.current;
    }, []);

    useEffect(() => {
        const poll = () => {
            if (document.visibilityState !== "hidden" && !inFlight.current) void refresh();
        };
        void refresh();
        const timer = setInterval(poll, pollMs);
        document.addEventListener("visibilitychange", poll);
        return () => {
            clearInterval(timer);
            document.removeEventListener("visibilitychange", poll);
        };
    }, [refresh, pollMs]);

    const run = useCallback(
        async <T>(key: string, command: string, args: Record<string, unknown>): Promise<T | undefined> => {
            if (busyRef.current.has(key)) return undefined;
            busyRef.current.add(key);
            setBusy((b) => ({ ...b, [key]: command }));
            try {
                return await invoke<T>(command, args);
            } finally {
                busyRef.current.delete(key);
                setBusy(({ [key]: _done, ...rest }) => rest);
                void refresh();
            }
        },
        [refresh],
    );

    return { overview, loadError, busy, refresh, run };
}

export type Emulators = ReturnType<typeof useEmulators>;
