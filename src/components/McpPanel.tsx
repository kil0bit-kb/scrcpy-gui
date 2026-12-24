import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Bot, Copy, Eye, EyeOff, Settings2, ShieldAlert, Smartphone, X } from "lucide-react";
import { useI18n } from "../i18n";
import { ConfirmDialog, useDialogKeys } from "./Emulators/EmulatorManager";
import { BUTTON_PLAIN, BUTTON_PRIMARY, StatusDot } from "./Emulators/shared";
import { McpClientKind, buildMcpConfig } from "./mcpConfig";
import Toggle, { PillSwitch } from "./Toggle";

export interface McpClient {
    name: string;
    version: string | null;
    lastSeen: number;
    requests: number;
}

export interface McpStatus {
    enabled: boolean;
    running: boolean;
    port: number;
    url: string;
    token: string;
    allowDestructive: boolean;
    allowPhysical: boolean;
    clients: McpClient[];
    error: string | null;
}

const LABEL = "block text-[9px] font-bold uppercase tracking-tight rtl:tracking-normal text-zinc-500";
const FIELD =
    "w-full min-w-0 bg-black/40 border border-zinc-800 rounded-lg px-2.5 text-[10px] font-mono text-zinc-200 outline-none focus:border-primary/40 focus-visible:outline-2 focus-visible:outline-primary";

interface SettingsDialogProps {
    status: McpStatus | null;
    error: string | null | undefined;
    send: (command: string, args?: Record<string, unknown>) => void;
    onRegenerate: () => void;
    onClose: () => void;
    /** False while the confirmation is on top: Escape and Tab belong to it then. */
    active: boolean;
}

function SettingsDialog({ status, error, send, onRegenerate, onClose, active }: SettingsDialogProps) {
    const { t } = useI18n();
    const ref = useRef<HTMLDivElement>(null);
    useDialogKeys(ref, onClose, active);
    const [portDraft, setPortDraft] = useState("");
    const [portInvalid, setPortInvalid] = useState(false);
    const [showToken, setShowToken] = useState(false);

    useEffect(() => {
        setPortDraft(status ? String(status.port) : "");
        setPortInvalid(false);
    }, [status?.port]);

    const applyPort = () => {
        if (!status) return;
        const port = Number(portDraft);
        const valid = /^\d+$/.test(portDraft) && port >= 1024 && port <= 65535;
        setPortInvalid(!valid);
        if (valid && port !== status.port) send("mcp_configure", { port });
    };

    const permission = (key: "allowDestructive" | "allowPhysical", icon: React.ElementType) => (
        <div>
            <Toggle
                checked={!!status?.[key]}
                onChange={(v) => send("mcp_configure", { [key]: v })}
                icon={icon}
                label={t(`mcp.${key}`)}
                disabled={!status}
                danger={key === "allowDestructive"}
                wrap
            />
            <p className="px-2 text-[10px] text-zinc-500 leading-relaxed">{t(`mcp.${key}Description`)}</p>
        </div>
    );

    return (
        <div className="fixed inset-0 z-[260] flex items-center justify-center p-4 sm:p-6">
            <div
                className="absolute inset-0 bg-black/60 backdrop-blur-md"
                data-testid="mcp-overlay"
                onClick={onClose}
            />
            <div
                ref={ref}
                role="dialog"
                aria-modal="true"
                aria-labelledby="mcp-settings-title"
                className="modal-surface relative w-full max-w-sm max-h-full overflow-y-auto custom-scrollbar shadow-[0_20px_60px_-15px_rgba(0,0,0,0.75)]"
            >
                <div className="absolute top-0 left-0 right-0 h-[2px] bg-gradient-to-r from-transparent via-primary to-transparent opacity-70" />

                <div className="flex items-center justify-between gap-2 px-5 pt-4">
                    <h3
                        id="mcp-settings-title"
                        className="text-sm font-black uppercase tracking-[0.22em] rtl:tracking-normal text-white"
                    >
                        {t("mcp.settingsTitle")}
                    </h3>
                    <button
                        type="button"
                        onClick={onClose}
                        className="p-2 rounded-xl text-zinc-500 hover:text-white hover:bg-white/5 transition-all active:scale-95"
                        aria-label={t("common.close")}
                    >
                        <X size={18} />
                    </button>
                </div>

                <div className="px-5 py-4 space-y-3">
                    {error && (
                        <p role="alert" className="text-[10px] text-red-400 leading-relaxed break-words">
                            {error}
                        </p>
                    )}
                    <label className={LABEL}>
                        {t("mcp.port")}
                        <input
                            type="number"
                            min={1024}
                            max={65535}
                            dir="ltr"
                            value={portDraft}
                            disabled={!status}
                            aria-invalid={portInvalid}
                            aria-describedby={portInvalid ? "mcp-port-error" : undefined}
                            onChange={(e) => setPortDraft(e.target.value)}
                            onBlur={applyPort}
                            onKeyDown={(e) => e.key === "Enter" && applyPort()}
                            className={`${FIELD} py-1.5 no-spinner mt-1`}
                        />
                    </label>
                    {portInvalid && (
                        <p id="mcp-port-error" role="alert" className="text-[10px] text-red-400">
                            {t("mcp.invalidPort")}
                        </p>
                    )}
                    <label className={LABEL}>
                        {t("mcp.url")}
                        <input
                            type="text"
                            readOnly
                            dir="ltr"
                            value={status?.url ?? ""}
                            className={`${FIELD} py-1.5 mt-1`}
                        />
                    </label>
                    <div>
                        <label htmlFor="mcp-token" className={LABEL}>
                            {t("mcp.token")}
                        </label>
                        <div className="flex gap-1 mt-1">
                            <input
                                id="mcp-token"
                                type={showToken ? "text" : "password"}
                                readOnly
                                dir="ltr"
                                value={status?.token ?? ""}
                                className={`${FIELD} py-1.5`}
                            />
                            <button
                                type="button"
                                className={BUTTON_PLAIN}
                                aria-label={t(showToken ? "mcp.hideToken" : "mcp.showToken")}
                                title={t(showToken ? "mcp.hideToken" : "mcp.showToken")}
                                onClick={() => setShowToken((shown) => !shown)}
                            >
                                {showToken ? (
                                    <EyeOff size={12} aria-hidden="true" />
                                ) : (
                                    <Eye size={12} aria-hidden="true" />
                                )}
                            </button>
                        </div>
                        <button
                            type="button"
                            className={`${BUTTON_PLAIN} mt-1`}
                            disabled={!status}
                            onClick={onRegenerate}
                        >
                            {t("mcp.regenerate")}
                        </button>
                    </div>
                    <div className="pt-2 border-t border-zinc-800/50 space-y-2">
                        {permission("allowDestructive", ShieldAlert)}
                        {permission("allowPhysical", Smartphone)}
                    </div>
                </div>

                <div className="px-5 pb-5">
                    <button
                        type="button"
                        onClick={onClose}
                        className="w-full py-3 rounded-2xl bg-primary text-on-primary text-[10px] font-black uppercase tracking-[0.18em] rtl:tracking-normal hover:scale-[1.02] transition-all active:scale-95"
                    >
                        {t("mcp.done")}
                    </button>
                </div>
            </div>
        </div>
    );
}

export default function McpPanel() {
    const { t } = useI18n();
    const [status, setStatus] = useState<McpStatus | null>(null);
    const [actionError, setActionError] = useState<string | null>(null);
    const [isSettingsOpen, setIsSettingsOpen] = useState(false);
    const [isConfirming, setIsConfirming] = useState(false);
    const [client, setClient] = useState<McpClientKind>("claude");
    const [copyResult, setCopyResult] = useState<"copied" | "copyFailed" | null>(null);

    const refresh = () => invoke<McpStatus>("mcp_status").then(setStatus, (e) => setActionError(String(e)));

    const send = async (command: string, args?: Record<string, unknown>) => {
        try {
            setStatus(await invoke<McpStatus>(command, args));
            setActionError(null);
        } catch (e) {
            setActionError(String(e));
        }
    };

    useEffect(() => {
        const unlisten = listen<McpStatus>("mcp-status", (event) => setStatus(event.payload));
        void refresh();
        return () => {
            void unlisten.then((f) => f());
        };
    }, []);

    useEffect(() => {
        if (!status?.enabled) return;
        const timer = setInterval(() => void refresh(), 10000);
        return () => clearInterval(timer);
    }, [status?.enabled]);

    // A "Copied" note no longer holds once the snippet would differ.
    useEffect(() => setCopyResult(null), [client, status?.url, status?.token]);

    const copy = async () => {
        if (!status) return;
        try {
            await navigator.clipboard.writeText(buildMcpConfig(client, status.url, status.token));
            setCopyResult("copied");
        } catch {
            setCopyResult("copyFailed");
        }
    };

    const state = status?.error ? "error" : status?.running ? "running" : "stopped";
    const error = actionError ?? status?.error;
    const clients = status?.clients ?? [];
    const names = clients.map((c) => [c.name, c.version].filter(Boolean).join(" ")).join(", ");
    const clientsLine = clients.length ? t("mcp.clients", { count: clients.length, names }) : t("mcp.noClients");

    return (
        <>
            <section aria-labelledby="mcp-panel-title" className="card relative flex-1 space-y-2">
                <div className="flex items-center gap-2 border-b border-zinc-800/50 pb-1">
                    <Bot size={12} aria-hidden="true" className="text-zinc-500 shrink-0" />
                    <h2
                        id="mcp-panel-title"
                        className="min-w-0 truncate text-[10px] font-black uppercase text-zinc-400 tracking-widest"
                    >
                        {t("mcp.title")}
                    </h2>
                    <div className="ms-auto flex items-center gap-2">
                        <button
                            type="button"
                            onClick={() => setIsSettingsOpen(true)}
                            className="shrink-0 p-1.5 rounded-lg border border-zinc-800 bg-zinc-950/40 text-zinc-500 hover:text-white hover:border-primary/40 hover:bg-primary/10 transition-all active:scale-95"
                            aria-label={t("mcp.openSettings")}
                            title={t("mcp.openSettings")}
                        >
                            <Settings2 size={12} />
                        </button>
                        <PillSwitch
                            checked={!!status?.enabled}
                            label={t("mcp.enable")}
                            disabled={!status}
                            onClick={() => void send("mcp_configure", { enabled: !status?.enabled })}
                        />
                    </div>
                </div>

                <div>
                    <p role="status" className="flex items-center gap-2 text-[10px] text-zinc-400">
                        <StatusDot state={state === "error" ? "unhealthy" : state} />
                        <span>
                            {t(`mcp.${state}`)}
                            {state === "running" && (
                                <>
                                    {" · "}
                                    <bdi dir="ltr">127.0.0.1:{status?.port}</bdi>
                                </>
                            )}
                        </span>
                    </p>
                    {error && (
                        <p role="alert" className="text-[10px] text-red-400 leading-relaxed break-words">
                            {error}
                        </p>
                    )}

                    <p className="truncate text-[10px] text-zinc-400" title={clientsLine}>
                        {clientsLine}
                    </p>
                </div>

                <div>
                    <div className="flex gap-1">
                        <select
                            aria-label={t("mcp.copyTitle")}
                            title={t("mcp.copyTitle")}
                            value={client}
                            onChange={(e) => setClient(e.target.value as McpClientKind)}
                            className={`${FIELD} py-1 flex-1`}
                        >
                            <option value="claude">Claude Code</option>
                            <option value="codex">Codex</option>
                            <option value="vscode">VS Code</option>
                            <option value="generic">{t("mcp.generic")}</option>
                        </select>
                        <button type="button" className={BUTTON_PRIMARY} disabled={!status} onClick={() => void copy()}>
                            <Copy size={12} aria-hidden="true" />
                            {t("mcp.copy")}
                        </button>
                    </div>
                    {/* Stays mounted so that it is announced. "Copied" sits in the card's bottom padding: no height. */}
                    <p
                        role="status"
                        className={
                            copyResult === "copied"
                                ? "absolute inset-x-0 bottom-0.5 text-center text-[10px] leading-none text-zinc-400"
                                : copyResult
                                  ? "mt-1 text-[10px] text-zinc-400 leading-relaxed"
                                  : "sr-only"
                        }
                    >
                        {copyResult && t(`mcp.${copyResult}`)}
                    </p>
                </div>
            </section>

            {isSettingsOpen && (
                <SettingsDialog
                    status={status}
                    error={error}
                    send={(command, args) => void send(command, args)}
                    onRegenerate={() => setIsConfirming(true)}
                    onClose={() => setIsSettingsOpen(false)}
                    active={!isConfirming}
                />
            )}
            {isConfirming && (
                <ConfirmDialog
                    dialog={{
                        title: t("mcp.regenerateTitle"),
                        message: t("mcp.regenerateMessage"),
                        kind: "warning",
                        actionLabel: t("mcp.regenerate"),
                        onConfirm: () => void send("mcp_regenerate_token"),
                    }}
                    onClose={() => setIsConfirming(false)}
                />
            )}
        </>
    );
}
