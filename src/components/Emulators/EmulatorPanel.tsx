import { useState } from "react";
import { Loader2, MonitorSmartphone, RefreshCw, RotateCw, Settings2, Square, TriangleAlert } from "lucide-react";
import { useI18n } from "../../i18n";
import { Avd, errorText, useEmulators } from "../../hooks/useEmulators";
import EmulatorManager from "./EmulatorManager";
import { BUTTON_PLAIN, BUTTON_PRIMARY, StatusDot, busyKey, versionLabel } from "./shared";

interface EmulatorPanelProps {
    onOpenScreen: (serial: string) => Promise<void> | void;
    onError: (title: string, message: string) => void;
}

export default function EmulatorPanel({ onOpenScreen, onError }: EmulatorPanelProps) {
    const { t } = useI18n();
    const emulators = useEmulators();
    const { overview, loadError, busy, refresh, run } = emulators;
    const [opening, setOpening] = useState<string | null>(null);
    const [managing, setManaging] = useState(false);

    const act = async (avd: Avd, command: string, args: Record<string, unknown> = {}) => {
        try {
            await run(avd.name, command, { name: avd.name, ...args });
        } catch (e) {
            onError(t("emulators.errorTitle", { name: avd.name }), errorText(e));
        }
    };

    const openScreen = async (avd: Avd) => {
        if (!avd.serial || opening) return;
        setOpening(avd.name);
        try {
            await onOpenScreen(avd.serial);
        } finally {
            setOpening(null);
        }
    };

    const hint = (text: string) => <p className="text-[11px] text-zinc-400 leading-relaxed py-2">{text}</p>;

    let body;
    if (!overview) {
        body = loadError ? null : hint(t("emulators.loading"));
    } else if (!overview.sdkPath) {
        body = hint(t("emulators.noSdk"));
    } else if (overview.avds.length === 0) {
        body = hint(t("emulators.noAvds"));
    } else {
        body = (
            // From lg up the list takes the card's leftover height and never makes the row taller.
            <ul className="max-h-[232px] lg:max-h-none lg:flex-[1_1_0px] lg:min-h-[120px] overflow-y-auto custom-scrollbar space-y-1.5">
                {overview.avds.map((avd) => {
                    const working = busy[avd.name] ?? (opening === avd.name ? "open" : undefined);
                    const status = [
                        working ? t(busyKey(working)) : t(`emulators.state.${avd.state}`),
                        // Only an emulator started by another program can have a window.
                        avd.state !== "stopped" && avd.mode === "windowed" ? t("emulators.mode.windowed") : null,
                    ].filter(Boolean);
                    return (
                        <li key={avd.name} className="rounded-lg border border-zinc-800/50 bg-black/20 p-2">
                            <div className="flex items-baseline gap-2">
                                <StatusDot state={avd.state} />
                                <bdi
                                    className="flex-1 min-w-0 truncate text-[11px] font-bold text-zinc-200"
                                    title={avd.name}
                                >
                                    {avd.name}
                                </bdi>
                                <span className="shrink-0 text-[10px] text-zinc-400">{versionLabel(avd)}</span>
                            </div>
                            <p role="status" className="flex items-center gap-1 mt-0.5 ps-4 text-[10px] text-zinc-400">
                                {working && <Loader2 size={10} aria-hidden="true" className="animate-spin" />}
                                <span className="truncate">
                                    {status.join(" · ")}
                                    {avd.state !== "stopped" && avd.serial && (
                                        <>
                                            {" · "}
                                            <bdi dir="ltr">{avd.serial}</bdi>
                                        </>
                                    )}
                                </span>
                            </p>
                            <div className="flex flex-wrap items-center gap-1 mt-1.5">
                                {avd.state === "stopped" ? (
                                    <button
                                        type="button"
                                        className={BUTTON_PRIMARY}
                                        disabled={!!working}
                                        aria-label={`${t("emulators.start")} ${avd.name}`}
                                        onClick={() => act(avd, "emu_start", { cold: false })}
                                    >
                                        {t("emulators.start")}
                                    </button>
                                ) : (
                                    <>
                                        {/* Icons keep the row on one line in every language. */}
                                        <button
                                            type="button"
                                            className={BUTTON_PLAIN}
                                            disabled={!!working}
                                            aria-label={`${t("emulators.stop")} ${avd.name}`}
                                            title={t("emulators.stop")}
                                            onClick={() => act(avd, "emu_stop")}
                                        >
                                            <Square size={12} aria-hidden="true" />
                                        </button>
                                        <button
                                            type="button"
                                            className={BUTTON_PLAIN}
                                            disabled={!!working}
                                            aria-label={`${t("emulators.restart")} ${avd.name}`}
                                            title={t("emulators.restart")}
                                            onClick={() => act(avd, "emu_restart", { cold: false })}
                                        >
                                            <RotateCw size={12} aria-hidden="true" />
                                        </button>
                                        <button
                                            type="button"
                                            className={BUTTON_PRIMARY}
                                            disabled={!!working || avd.state !== "running" || !avd.serial}
                                            aria-label={`${t("emulators.openScreen")} ${avd.name}`}
                                            onClick={() => openScreen(avd)}
                                        >
                                            {t("emulators.openScreen")}
                                        </button>
                                    </>
                                )}
                            </div>
                        </li>
                    );
                })}
            </ul>
        );
    }

    return (
        <div className="flex-1 flex flex-col">
            <section
                aria-labelledby="emulator-panel-title"
                className="card flex-1 flex flex-col gap-2 min-h-0"
            >
                <div className="flex flex-wrap items-center gap-2 border-b border-zinc-800/50 pb-2">
                    <h2
                        id="emulator-panel-title"
                        className="flex items-center gap-2 text-[11px] font-black uppercase tracking-widest text-zinc-400"
                    >
                        <MonitorSmartphone size={14} aria-hidden="true" className="text-primary" />
                        {t("emulators.title")}
                    </h2>
                    <div className="flex items-center gap-1 ms-auto">
                        <button
                            type="button"
                            className={BUTTON_PLAIN}
                            aria-label={t("emulators.refresh")}
                            title={t("emulators.refresh")}
                            onClick={() => void refresh()}
                        >
                            <RefreshCw size={12} aria-hidden="true" />
                        </button>
                        <button
                            type="button"
                            className={BUTTON_PLAIN}
                            disabled={!overview?.sdkPath}
                            onClick={() => setManaging(true)}
                        >
                            <Settings2 size={12} aria-hidden="true" />
                            {t("emulators.manage")}
                        </button>
                    </div>
                </div>
                {loadError && (
                    <p role="alert" className="text-[10px] text-zinc-300 leading-relaxed break-words line-clamp-3">
                        <TriangleAlert size={10} aria-hidden="true" className="inline me-1 text-red-500" />
                        {t("emulators.loadFailed", { error: loadError })}
                    </p>
                )}
                {body}
            </section>
            {managing && <EmulatorManager emulators={emulators} onClose={() => setManaging(false)} />}
        </div>
    );
}
