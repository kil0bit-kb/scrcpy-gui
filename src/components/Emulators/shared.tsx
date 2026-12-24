import { TriangleAlert } from "lucide-react";
import { AvdState } from "../../hooks/useEmulators";

export const BUTTON =
    "inline-flex items-center justify-center gap-1.5 px-2 py-1 rounded-md border text-[10px] font-black uppercase tracking-wide rtl:tracking-normal transition-colors disabled:opacity-40 disabled:cursor-not-allowed focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-primary";
export const BUTTON_PLAIN = `${BUTTON} bg-zinc-800/50 border-zinc-800 text-zinc-300 enabled:hover:border-primary/40 enabled:hover:text-white`;
export const BUTTON_PRIMARY = `${BUTTON} bg-primary border-primary text-on-primary enabled:hover:brightness-110`;

// Shape differs per state as well as colour, and the text next to it says the same.
export function StatusDot({ state }: { state: AvdState }) {
    if (state === "unhealthy") {
        return <TriangleAlert size={10} aria-hidden="true" className="text-red-500 shrink-0" />;
    }
    const look = {
        running: "bg-emerald-500",
        booting: "bg-amber-500 animate-pulse motion-reduce:animate-none",
        stopped: "border border-zinc-500",
    }[state];
    return <span aria-hidden="true" className={`w-2 h-2 rounded-full shrink-0 ${look}`} />;
}

export function versionLabel(avd: { androidVersion: string | null; apiLevel: string | null }) {
    if (avd.androidVersion) return `Android ${avd.androidVersion}`;
    return avd.apiLevel ? `API ${avd.apiLevel}` : "";
}

const BUSY_KEYS: Record<string, string> = {
    emu_start: "emulators.starting",
    emu_stop: "emulators.stopping",
    emu_restart: "emulators.restarting",
    open: "emulators.opening",
};
export const busyKey = (command: string) => BUSY_KEYS[command] ?? "emulators.working";
