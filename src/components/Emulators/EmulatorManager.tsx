import { FormEvent, ReactNode, RefObject, useEffect, useRef, useState } from "react";
import { Loader2, Plus, X } from "lucide-react";
import { invoke } from "@tauri-apps/api/core";
import { useI18n } from "../../i18n";
import {
    Avd,
    AvdConfig,
    Backup,
    Emulators,
    NEEDS_CONFIRMATION,
    Snapshot,
    SystemImage,
    errorText,
} from "../../hooks/useEmulators";
import ThemedModal from "../ThemedModal";
import { BUTTON_PLAIN, BUTTON_PRIMARY, BUTTON, StatusDot, busyKey, versionLabel } from "./shared";

const NAME_PATTERN = /^(?![-.])[A-Za-z0-9._-]+$/;
const DEFAULT_CONFIG: AvdConfig = {
    ramMb: 2048,
    cores: 4,
    width: 1080,
    height: 2400,
    density: 420,
    storageMb: 6144,
    gpu: "auto",
};
const GPU_MODES = ["auto", "host", "swiftshader_indirect", "angle_indirect", "off"];
const NUMBER_FIELDS = [
    ["ramMb", "ram", 512, undefined],
    ["cores", "cores", 1, undefined],
    ["width", "width", 240, 7680],
    ["height", "height", 240, 7680],
    ["density", "density", 80, 960],
    ["storageMb", "storage", 2048, undefined],
] as const;

const FIELD =
    "w-full min-w-0 bg-black/40 border border-zinc-800 rounded-lg px-2.5 py-1.5 text-xs text-zinc-200 [&>option]:bg-zinc-900 disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-primary";
const BUTTON_DANGER = `${BUTTON} border-red-500/40 text-red-400 enabled:hover:bg-red-500/10 [[data-mode=light]_&]:text-red-700`;
const HEADING = "text-[11px] font-black uppercase tracking-widest rtl:tracking-normal text-zinc-400";
const NOTE = "text-[11px] text-zinc-400 leading-relaxed";

export interface Dialog {
    title: string;
    message: string;
    kind: "warning" | "error" | "info";
    actionLabel: string;
    onConfirm?: () => void;
}

/** Initial focus, Tab wrapping, Escape and focus return for the topmost dialog. */
export function useDialogKeys(ref: RefObject<HTMLElement | null>, onClose: () => void, active: boolean) {
    const close = useRef(onClose);
    close.current = onClose;
    useEffect(() => {
        const previous = document.activeElement as HTMLElement | null;
        ref.current?.querySelector<HTMLElement>("button")?.focus();
        return () => previous?.focus();
    }, [ref]);
    useEffect(() => {
        if (!active) return;
        const onKey = (e: KeyboardEvent) => {
            if (e.key === "Escape") {
                e.preventDefault();
                close.current();
                return;
            }
            if (e.key !== "Tab" || !ref.current) return;
            const items = Array.from(
                ref.current.querySelectorAll<HTMLElement>(
                    "button:not(:disabled), input:not(:disabled), select:not(:disabled)",
                ),
            );
            const first = items[0];
            const last = items[items.length - 1];
            const inside = ref.current.contains(document.activeElement);
            if (!inside || document.activeElement === (e.shiftKey ? first : last)) {
                e.preventDefault();
                (e.shiftKey ? last : first)?.focus();
            }
        };
        document.addEventListener("keydown", onKey);
        return () => document.removeEventListener("keydown", onKey);
    }, [ref, active]);
}

export function ConfirmDialog({ dialog, onClose }: { dialog: Dialog; onClose: () => void }) {
    const { t } = useI18n();
    const ref = useRef<HTMLDivElement>(null);
    useDialogKeys(ref, onClose, true);
    return (
        <div ref={ref} role="alertdialog" aria-modal="true" aria-label={dialog.title}>
            <ThemedModal
                isOpen
                onClose={onClose}
                title={dialog.title}
                message={dialog.message}
                kind={dialog.kind}
                actionLabel={dialog.actionLabel}
                onAction={dialog.onConfirm}
                showCancel={!!dialog.onConfirm}
                cancelLabel={t("common.cancel")}
            />
        </div>
    );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
    return (
        <label className="block min-w-0 space-y-1">
            <span className="block text-[10px] font-bold text-zinc-400">{label}</span>
            {children}
        </label>
    );
}

type Draft = Record<keyof AvdConfig, string>;
const toDraft = (config: AvdConfig) =>
    Object.fromEntries(
        Object.keys(DEFAULT_CONFIG).map((k) => [k, String(config[k as keyof AvdConfig] ?? "")]),
    ) as Draft;
const parseValue = (key: string, value: string) => (key === "gpu" ? value : Number(value));

function ConfigFields({ draft, onChange }: { draft: Draft; onChange: (draft: Draft) => void }) {
    const { t } = useI18n();
    const gpu = draft.gpu && !GPU_MODES.includes(draft.gpu) ? [draft.gpu, ...GPU_MODES] : GPU_MODES;
    return (
        <div className="grid grid-cols-2 gap-2">
            {NUMBER_FIELDS.map(([key, label, min, max]) => (
                <Field key={key} label={t(`emulators.field.${label}`)}>
                    <input
                        type="number"
                        dir="ltr"
                        min={min}
                        max={max}
                        className={FIELD}
                        value={draft[key]}
                        onChange={(e) => onChange({ ...draft, [key]: e.target.value })}
                    />
                </Field>
            ))}
            <Field label={t("emulators.field.gpu")}>
                <select
                    className={FIELD}
                    value={draft.gpu}
                    onChange={(e) => onChange({ ...draft, gpu: e.target.value })}
                >
                    {!draft.gpu && <option value="" />}
                    {gpu.map((mode) => (
                        <option key={mode} value={mode}>
                            {mode}
                        </option>
                    ))}
                </select>
            </Field>
        </div>
    );
}

function ImageSelect({
    images,
    value,
    onChange,
}: {
    images: SystemImage[];
    value: string;
    onChange: (value: string) => void;
}) {
    const { t } = useI18n();
    return (
        <Field label={t("emulators.field.image")}>
            <select dir="ltr" required className={FIELD} value={value} onChange={(e) => onChange(e.target.value)}>
                {!images.some((i) => i.package === value) && <option value={value}>{value}</option>}
                {images.map((image) => (
                    <option key={image.package} value={image.package}>
                        {versionLabel(image)} · {image.tagDisplay} · {image.abi}
                    </option>
                ))}
            </select>
        </Field>
    );
}

interface PaneProps {
    emulators: Emulators;
    ask: (dialog: Dialog) => void;
    /** Runs a command and reports a failure in the manager's own dialog. */
    attempt: (key: string, command: string, args: Record<string, unknown>) => Promise<boolean>;
}

function CreateForm({ emulators, attempt, onCreated }: PaneProps & { onCreated: (name: string) => void }) {
    const { t } = useI18n();
    const images = emulators.overview?.images ?? [];
    const [name, setName] = useState("");
    const [image, setImage] = useState(images[0]?.package ?? "");
    const [draft, setDraft] = useState(() => toDraft(DEFAULT_CONFIG));
    const invalid = !!name && !NAME_PATTERN.test(name);
    const exists = !!emulators.overview?.avds.some((a) => a.name === name);
    const busy = !!emulators.busy[name];

    const submit = async (e: FormEvent) => {
        e.preventDefault();
        const config = Object.fromEntries(
            Object.entries(draft)
                .filter(([, v]) => v !== "")
                .map(([k, v]) => [k, parseValue(k, v)]),
        );
        if (await attempt(name, "emu_create", { name, image, config })) onCreated(name);
    };

    if (images.length === 0) return <p className={NOTE}>{t("emulators.noImages")}</p>;
    return (
        <form onSubmit={submit} className="space-y-3">
            <h3 className={HEADING}>{t("emulators.createTitle")}</h3>
            <Field label={t("emulators.field.name")}>
                <input dir="ltr" required className={FIELD} value={name} onChange={(e) => setName(e.target.value)} />
            </Field>
            {(invalid || exists) && (
                <p role="alert" className={NOTE}>
                    {t(invalid ? "emulators.invalidName" : "emulators.nameTaken")}
                </p>
            )}
            <ImageSelect images={images} value={image} onChange={setImage} />
            <ConfigFields draft={draft} onChange={setDraft} />
            <button type="submit" className={BUTTON_PRIMARY} disabled={!name || invalid || exists || busy}>
                {busy && <Loader2 size={12} aria-hidden="true" className="animate-spin" />}
                {t("emulators.create")}
            </button>
        </form>
    );
}

function HardwareForm({ avd, emulators, ask, attempt }: PaneProps & { avd: Avd }) {
    const { t } = useI18n();
    const [draft, setDraft] = useState(() => toDraft(avd.config));
    const [image, setImage] = useState(avd.imagePackage ?? "");
    const locked = avd.state !== "stopped" || !!emulators.busy[avd.name];

    const config = Object.fromEntries(
        Object.entries(draft)
            .filter(([k, v]) => v !== "" && v !== String(avd.config[k as keyof AvdConfig] ?? ""))
            .map(([k, v]) => [k, parseValue(k, v)]),
    ) as Partial<AvdConfig>;
    const newImage = image && image !== avd.imagePackage ? image : null;
    const erases = !!newImage || config.storageMb !== undefined;
    const changed = !!newImage || Object.keys(config).length > 0;

    const save = async (confirmed: boolean) => {
        const args = { name: avd.name, config, image: newImage, confirmed };
        if (confirmed) {
            await attempt(avd.name, "emu_edit", args);
            return;
        }
        try {
            await emulators.run(avd.name, "emu_edit", args);
        } catch (e) {
            if (String(e).startsWith(NEEDS_CONFIRMATION)) confirmErase();
            else
                ask({
                    title: t("emulators.failedTitle"),
                    message: errorText(e),
                    kind: "error",
                    actionLabel: t("common.ok"),
                });
        }
    };
    const confirmErase = () =>
        ask({
            title: t("emulators.eraseTitle"),
            message: t("emulators.eraseMessage", { name: avd.name }),
            kind: "warning",
            actionLabel: t("emulators.eraseAction"),
            onConfirm: () => void save(true),
        });

    return (
        <form
            className="space-y-3"
            onSubmit={(e) => {
                e.preventDefault();
                if (erases) confirmErase();
                else void save(false);
            }}
        >
            <fieldset disabled={locked} className="space-y-3 min-w-0">
                <ImageSelect images={emulators.overview?.images ?? []} value={image} onChange={setImage} />
                <ConfigFields draft={draft} onChange={setDraft} />
            </fieldset>
            <p className={NOTE}>
                {t("emulators.coldBootNote")} {t("emulators.eraseNote")}
            </p>
            <button type="submit" className={BUTTON_PRIMARY} disabled={locked || !changed}>
                {t("emulators.save")}
            </button>
        </form>
    );
}

function Snapshots({ avd, emulators, ask, attempt }: PaneProps & { avd: Avd }) {
    const { t, locale } = useI18n();
    const [snapshots, setSnapshots] = useState<Snapshot[] | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [name, setName] = useState("");
    const busy = !!emulators.busy[avd.name];
    const running = avd.state === "running";

    const load = async () => {
        try {
            setSnapshots(await invoke<Snapshot[]>("emu_snapshots", { name: avd.name }));
            setError(null);
        } catch (e) {
            setError(String(e));
        }
    };
    // Any command on this AVD (wipe, edit, restart, ...) can change the list.
    useEffect(() => {
        if (!busy || snapshots === null) void load();
    }, [busy]);

    const act = (command: string, snapshot: string) => attempt(avd.name, command, { name: avd.name, snapshot });
    const invalid = !!name && (!NAME_PATTERN.test(name) || name === "default_boot");
    const withRestartNote = (message: string) =>
        running ? `${message} ${t("emulators.snapshotRestartNote")}` : message;

    return (
        <div className="space-y-3">
            <form
                className="flex items-end gap-2"
                onSubmit={async (e) => {
                    e.preventDefault();
                    if (await act("emu_snapshot_save", name)) setName("");
                }}
            >
                <div className="flex-1">
                    <Field label={t("emulators.snapshotName")}>
                        <input
                            dir="ltr"
                            className={FIELD}
                            value={name}
                            disabled={!running}
                            onChange={(e) => setName(e.target.value)}
                        />
                    </Field>
                </div>
                <button type="submit" className={BUTTON_PRIMARY} disabled={!running || busy || !name || invalid}>
                    {t("emulators.saveSnapshot")}
                </button>
            </form>
            {!running && <p className={NOTE}>{t("emulators.snapshotNeedsRunning")}</p>}
            {invalid && (
                <p role="alert" className={NOTE}>
                    {t("emulators.invalidName")}
                </p>
            )}
            {error && (
                <p role="alert" className={`${NOTE} break-words`}>
                    {error}
                </p>
            )}
            {snapshots?.length === 0 && <p className={NOTE}>{t("emulators.noSnapshots")}</p>}
            <ul className="space-y-1.5">
                {snapshots?.map((s) => (
                    <li key={s.name} className="flex items-center gap-2 rounded-lg border border-zinc-800 p-2">
                        <div className="flex-1 min-w-0">
                            <bdi className="block truncate text-[11px] font-bold text-zinc-200">{s.name}</bdi>
                            <span className="text-[10px] text-zinc-400">
                                {Math.round(s.sizeMb)} MB · {new Date(s.modified).toLocaleString(locale)}
                            </span>
                        </div>
                        {s.name !== "default_boot" && (
                            <button
                                type="button"
                                className={BUTTON_PLAIN}
                                disabled={busy}
                                aria-label={`${t("emulators.restore")} ${s.name}`}
                                onClick={() =>
                                    ask({
                                        title: t("emulators.restoreTitle"),
                                        message: withRestartNote(
                                            t("emulators.restoreMessage", { name: avd.name, snapshot: s.name }),
                                        ),
                                        kind: "warning",
                                        actionLabel: t("emulators.restore"),
                                        onConfirm: () => void act("emu_snapshot_restore", s.name),
                                    })
                                }
                            >
                                {t("emulators.restore")}
                            </button>
                        )}
                        <button
                            type="button"
                            className={BUTTON_DANGER}
                            disabled={busy}
                            aria-label={`${t("emulators.delete")} ${s.name}`}
                            onClick={() =>
                                ask({
                                    title: t("emulators.deleteSnapshotTitle"),
                                    message: withRestartNote(
                                        t("emulators.deleteSnapshotMessage", { name: avd.name, snapshot: s.name }),
                                    ),
                                    kind: "warning",
                                    actionLabel: t("emulators.delete"),
                                    onConfirm: () => void act("emu_snapshot_delete", s.name),
                                })
                            }
                        >
                            {t("emulators.delete")}
                        </button>
                    </li>
                ))}
            </ul>
        </div>
    );
}

function AvdDetail(props: PaneProps & { avd: Avd; onSelect: (name: string) => void }) {
    const { avd, emulators, ask, attempt, onSelect } = props;
    const { t } = useI18n();
    const [tab, setTab] = useState<"hardware" | "snapshots">("hardware");
    const [naming, setNaming] = useState<"rename" | "clone" | null>(null);
    const [newName, setNewName] = useState("");
    const working = emulators.busy[avd.name];
    const locked = avd.state !== "stopped" || !!working;
    const invalid = !!newName && !NAME_PATTERN.test(newName);
    const exists = !!emulators.overview?.avds.some((a) => a.name === newName);

    const submitName = async (e: FormEvent) => {
        e.preventDefault();
        const command = naming === "rename" ? "emu_rename" : "emu_clone";
        if (!(await attempt(avd.name, command, { name: avd.name, newName }))) return;
        setNaming(null);
        onSelect(newName);
        if (command === "emu_rename") {
            ask({
                title: t("emulators.renamedTitle"),
                message: t("emulators.renamedMessage", { old: avd.name, name: newName }),
                kind: "info",
                actionLabel: t("common.ok"),
            });
        }
    };

    const destroy = (command: "emu_delete" | "emu_wipe", title: string, message: string, label: string) =>
        ask({
            title: t(title),
            message: t(message, { name: avd.name }),
            kind: "warning",
            actionLabel: t(label),
            onConfirm: () => void attempt(avd.name, command, { name: avd.name }),
        });

    return (
        <div className="space-y-3">
            <div className="flex items-center gap-2">
                <StatusDot state={avd.state} />
                <h3 className="min-w-0 truncate text-sm font-bold text-zinc-200">
                    <bdi>{avd.name}</bdi>
                </h3>
                <span role="status" className="flex items-center gap-1 ms-auto text-[11px] text-zinc-400">
                    {working && <Loader2 size={12} aria-hidden="true" className="animate-spin" />}
                    {working ? t(busyKey(working)) : t(`emulators.state.${avd.state}`)} · {versionLabel(avd)}
                </span>
            </div>

            <div className="flex flex-wrap gap-1.5">
                <button
                    type="button"
                    className={BUTTON_PLAIN}
                    disabled={locked}
                    onClick={() => void attempt(avd.name, "emu_start", { name: avd.name, cold: true })}
                >
                    {t("emulators.coldBoot")}
                </button>
                {(["rename", "clone"] as const).map((kind) => (
                    <button
                        type="button"
                        key={kind}
                        className={BUTTON_PLAIN}
                        disabled={locked}
                        aria-expanded={naming === kind}
                        onClick={() => {
                            setNaming(naming === kind ? null : kind);
                            setNewName("");
                        }}
                    >
                        {t(`emulators.${kind}`)}
                    </button>
                ))}
                <button
                    type="button"
                    className={`${BUTTON_DANGER} ms-auto`}
                    disabled={locked}
                    onClick={() =>
                        destroy("emu_wipe", "emulators.wipeTitle", "emulators.wipeMessage", "emulators.wipe")
                    }
                >
                    {t("emulators.wipe")}
                </button>
                <button
                    type="button"
                    className={BUTTON_DANGER}
                    disabled={locked}
                    onClick={() =>
                        destroy("emu_delete", "emulators.deleteTitle", "emulators.deleteMessage", "emulators.delete")
                    }
                >
                    {t("emulators.delete")}
                </button>
            </div>
            {avd.state !== "stopped" && <p className={NOTE}>{t("emulators.stopFirst")}</p>}

            {avd.state === "running" && (
                <div className="space-y-1.5 rounded-lg border border-zinc-800 p-2">
                    <button
                        type="button"
                        role="switch"
                        aria-checked={avd.optimized}
                        disabled={!!working}
                        onClick={() => void attempt(avd.name, "emu_optimize", { name: avd.name, on: !avd.optimized })}
                        className="flex w-full items-center justify-between gap-2 rounded disabled:opacity-40 disabled:cursor-not-allowed focus-visible:outline-2 focus-visible:outline-primary"
                    >
                        <span className={HEADING}>{t("emulators.optimize")}</span>
                        <span
                            aria-hidden="true"
                            className={`w-6 h-3.5 shrink-0 rounded-full p-0.5 transition-all duration-300 ${avd.optimized ? "bg-primary" : "bg-zinc-800"}`}
                        >
                            <span
                                className={`block w-2.5 h-2.5 rounded-full shadow-sm transition-all duration-300 ${avd.optimized ? "bg-[var(--text-on-primary)] translate-x-2.5 rtl:-translate-x-2.5" : "bg-white translate-x-0"}`}
                            />
                        </span>
                    </button>
                    <p className={NOTE}>{t("emulators.optimizeNote")}</p>
                </div>
            )}

            {naming && (
                <form onSubmit={submitName} className="flex items-end gap-2">
                    <div className="flex-1">
                        <Field label={t("emulators.field.newName")}>
                            <input
                                autoFocus
                                dir="ltr"
                                className={FIELD}
                                value={newName}
                                onChange={(e) => setNewName(e.target.value)}
                            />
                        </Field>
                    </div>
                    <button type="submit" className={BUTTON_PRIMARY} disabled={locked || !newName || invalid || exists}>
                        {t(`emulators.${naming}`)}
                    </button>
                </form>
            )}
            {naming && (invalid || exists) && (
                <p role="alert" className={NOTE}>
                    {t(invalid ? "emulators.invalidName" : "emulators.nameTaken")}
                </p>
            )}

            <Tabs
                value={tab}
                onChange={setTab}
                options={[
                    ["hardware", t("emulators.hardware")],
                    ["snapshots", t("emulators.snapshots")],
                ]}
            />
            {tab === "hardware" ? <HardwareForm {...props} /> : <Snapshots {...props} />}
        </div>
    );
}

function Tabs<T extends string>({
    value,
    onChange,
    options,
}: {
    value: T;
    onChange: (value: T) => void;
    options: [T, string][];
}) {
    return (
        <div className="flex gap-1 rounded-lg border border-zinc-800/50 bg-black/40 p-1">
            {options.map(([id, label]) => (
                <button
                    type="button"
                    key={id}
                    aria-pressed={value === id}
                    onClick={() => onChange(id)}
                    className={`flex-1 py-1.5 rounded-md text-[10px] font-black uppercase tracking-widest rtl:tracking-normal focus-visible:outline-2 focus-visible:outline-primary ${value === id ? "bg-primary text-on-primary" : "text-zinc-400"}`}
                >
                    {label}
                </button>
            ))}
        </div>
    );
}

function Images({ emulators, ask, attempt }: PaneProps) {
    const { t } = useI18n();
    const [available, setAvailable] = useState<SystemImage[] | null>(null);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const [filter, setFilter] = useState("");

    const load = async () => {
        setLoading(true);
        setError(null);
        try {
            setAvailable(await invoke<SystemImage[]>("emu_available_images"));
        } catch (e) {
            setError(String(e));
        }
        setLoading(false);
    };

    const installed = emulators.overview?.images ?? [];
    const offered = available?.filter(
        (i) =>
            !installed.some((own) => own.package === i.package) &&
            i.package.toLowerCase().includes(filter.toLowerCase()),
    );

    const row = (image: SystemImage, action: ReactNode, note?: string) => (
        <li key={image.package} className="flex items-center gap-3 rounded-lg border border-zinc-800 p-2">
            <div className="flex-1 min-w-0">
                <p className="text-[11px] font-bold text-zinc-200">
                    {versionLabel(image)} · {image.tagDisplay} · <bdi dir="ltr">{image.abi}</bdi>
                </p>
                <p className="truncate text-[10px] text-zinc-400">
                    <bdi dir="ltr">{image.package}</bdi>
                    {image.sizeMb != null && ` · ${Math.round(image.sizeMb)} MB`}
                </p>
                {note && <p className="text-[10px] text-zinc-400">{note}</p>}
            </div>
            {emulators.busy[image.package] && <Loader2 size={12} aria-hidden="true" className="animate-spin" />}
            {action}
        </li>
    );

    return (
        <div className="space-y-4">
            <section className="space-y-2">
                <h3 className={HEADING}>{t("emulators.installedImages")}</h3>
                {installed.length === 0 && <p className={NOTE}>{t("emulators.noImages")}</p>}
                <ul className="space-y-1.5">
                    {installed.map((image) =>
                        row(
                            image,
                            <button
                                type="button"
                                className={BUTTON_DANGER}
                                disabled={image.usedBy.length > 0 || !!emulators.busy[image.package]}
                                aria-label={`${t("emulators.uninstall")} ${image.package}`}
                                onClick={() =>
                                    ask({
                                        title: t("emulators.uninstallTitle"),
                                        message: t("emulators.uninstallMessage", { image: image.package }),
                                        kind: "error",
                                        actionLabel: t("emulators.uninstall"),
                                        onConfirm: () =>
                                            void attempt(image.package, "emu_image_uninstall", {
                                                package: image.package,
                                            }),
                                    })
                                }
                            >
                                {t("emulators.uninstall")}
                            </button>,
                            image.usedBy.length ? t("emulators.usedBy", { names: image.usedBy.join(", ") }) : undefined,
                        ),
                    )}
                </ul>
            </section>
            <section className="space-y-2">
                <h3 className={HEADING}>{t("emulators.availableImages")}</h3>
                {!available && (
                    <button type="button" className={BUTTON_PLAIN} disabled={loading} onClick={load}>
                        {loading && <Loader2 size={12} aria-hidden="true" className="animate-spin" />}
                        {t(loading ? "emulators.working" : "emulators.showAvailable")}
                    </button>
                )}
                {error && (
                    <p role="alert" className={`${NOTE} break-words`}>
                        {error}
                    </p>
                )}
                {available && (
                    <input
                        aria-label={t("emulators.filter")}
                        placeholder={t("emulators.filter")}
                        className={FIELD}
                        value={filter}
                        onChange={(e) => setFilter(e.target.value)}
                    />
                )}
                <ul className="space-y-1.5">
                    {offered?.map((image) =>
                        row(
                            image,
                            <button
                                type="button"
                                className={BUTTON_PLAIN}
                                disabled={!!emulators.busy[image.package]}
                                aria-label={`${t("emulators.install")} ${image.package}`}
                                onClick={() =>
                                    ask({
                                        title: t("emulators.installTitle"),
                                        message: t("emulators.installMessage", { image: image.package }),
                                        kind: "info",
                                        actionLabel: t("emulators.install"),
                                        onConfirm: () =>
                                            void attempt(image.package, "emu_image_install", {
                                                package: image.package,
                                            }),
                                    })
                                }
                            >
                                {t("emulators.install")}
                            </button>,
                        ),
                    )}
                </ul>
            </section>
        </div>
    );
}

function Backups({ emulators, ask, attempt }: PaneProps) {
    const { t, locale } = useI18n();
    const [backups, setBackups] = useState<Backup[] | null>(null);
    const [error, setError] = useState<string | null>(null);

    const load = async () => {
        try {
            setBackups(await invoke<Backup[]>("emu_backups"));
            setError(null);
        } catch (e) {
            setError(String(e));
        }
    };
    useEffect(() => {
        void load();
    }, []);

    const confirm = (command: "emu_backup_restore" | "emu_backup_delete", backup: Backup) => {
        const restore = command === "emu_backup_restore";
        const values = { name: backup.avd, date: new Date(backup.created).toLocaleString(locale) };
        ask({
            title: t(restore ? "emulators.backupRestoreTitle" : "emulators.backupDeleteTitle"),
            message: t(restore ? "emulators.backupRestoreMessage" : "emulators.backupDeleteMessage", values),
            kind: restore ? "warning" : "error",
            actionLabel: t(restore ? "emulators.restore" : "emulators.delete"),
            onConfirm: () => void attempt(backup.avd, command, { id: backup.id }).then(load),
        });
    };

    return (
        <div className="space-y-2">
            <p className={NOTE}>{t("emulators.backupNote")}</p>
            {error && (
                <p role="alert" className={`${NOTE} break-words`}>
                    {error}
                </p>
            )}
            {backups?.length === 0 && <p className={NOTE}>{t("emulators.noBackups")}</p>}
            <ul className="space-y-1.5">
                {backups?.map((backup) => {
                    const owner = emulators.overview?.avds.find((a) => a.name === backup.avd);
                    const running = !!owner && owner.state !== "stopped";
                    const busy = !!emulators.busy[backup.avd];
                    const label = `${backup.avd} ${new Date(backup.created).toLocaleString(locale)}`;
                    return (
                        <li key={backup.id} className="flex items-center gap-2 rounded-lg border border-zinc-800 p-2">
                            <div className="flex-1 min-w-0">
                                <bdi className="block truncate text-[11px] font-bold text-zinc-200">{backup.avd}</bdi>
                                <p className="text-[10px] text-zinc-400">
                                    {t(`emulators.operation.${backup.operation}`)} ·{" "}
                                    {new Date(backup.created).toLocaleString(locale)} · {Math.round(backup.sizeMb)} MB
                                </p>
                                {running && (
                                    <p className="text-[10px] text-zinc-400">{t("emulators.backupNeedsStopped")}</p>
                                )}
                            </div>
                            {busy && <Loader2 size={12} aria-hidden="true" className="animate-spin" />}
                            <button
                                type="button"
                                className={BUTTON_PLAIN}
                                disabled={running || busy}
                                aria-label={`${t("emulators.restore")} ${label}`}
                                onClick={() => confirm("emu_backup_restore", backup)}
                            >
                                {t("emulators.restore")}
                            </button>
                            <button
                                type="button"
                                className={BUTTON_DANGER}
                                disabled={busy}
                                aria-label={`${t("emulators.delete")} ${label}`}
                                onClick={() => confirm("emu_backup_delete", backup)}
                            >
                                {t("emulators.delete")}
                            </button>
                        </li>
                    );
                })}
            </ul>
        </div>
    );
}

export default function EmulatorManager({ emulators, onClose }: { emulators: Emulators; onClose: () => void }) {
    const { t } = useI18n();
    const [tab, setTab] = useState<"devices" | "images" | "backups">("devices");
    // null follows the first AVD; "" is the create form.
    const [selected, setSelected] = useState<string | null>(null);
    const [dialog, setDialog] = useState<Dialog | null>(null);
    const ref = useRef<HTMLDivElement>(null);
    useDialogKeys(ref, onClose, !dialog);

    const avds = emulators.overview?.avds ?? [];
    const avd = selected === "" ? undefined : (avds.find((a) => a.name === selected) ?? avds[0]);

    const attempt: PaneProps["attempt"] = async (key, command, args) => {
        try {
            await emulators.run(key, command, args);
            return true;
        } catch (e) {
            setDialog({
                title: t("emulators.failedTitle"),
                message: errorText(e),
                kind: "error",
                actionLabel: t("common.ok"),
            });
            return false;
        }
    };
    const pane: PaneProps = { emulators, ask: setDialog, attempt };

    return (
        <>
            <div className="fixed inset-0 z-[250] flex items-center justify-center p-8">
                <div className="absolute inset-0 bg-black/60 backdrop-blur-md" onClick={onClose} />
                <div
                    ref={ref}
                    role="dialog"
                    aria-modal="true"
                    aria-labelledby="emulator-manager-title"
                    className="relative flex h-[760px] max-h-full w-full max-w-3xl flex-col overflow-hidden modal-surface shadow-[0_20px_60px_-15px_rgba(0,0,0,0.7)]"
                >
                    <div className="flex items-center gap-4 p-4 border-b border-zinc-800">
                        <h2
                            id="emulator-manager-title"
                            className="text-sm font-black uppercase tracking-tight text-white"
                        >
                            {t("emulators.managerTitle")}
                        </h2>
                        <div className="w-96 ms-auto">
                            <Tabs
                                value={tab}
                                onChange={setTab}
                                options={[
                                    ["devices", t("emulators.devices")],
                                    ["images", t("emulators.images")],
                                    ["backups", t("emulators.backups")],
                                ]}
                            />
                        </div>
                        <button type="button" className={BUTTON_PLAIN} aria-label={t("common.close")} onClick={onClose}>
                            <X size={16} aria-hidden="true" />
                        </button>
                    </div>
                    {!!emulators.overview?.problems.length && (
                        <ul className="max-h-16 overflow-y-auto border-b border-zinc-800 bg-amber-500/10 px-4 py-2 text-[11px] text-zinc-300">
                            {emulators.overview.problems.map((problem) => (
                                <li key={problem}>{problem}</li>
                            ))}
                        </ul>
                    )}
                    {tab === "devices" ? (
                        <div className="flex min-h-0 flex-1">
                            <nav
                                aria-label={t("emulators.devices")}
                                className="w-52 shrink-0 overflow-y-auto custom-scrollbar border-e border-zinc-800 p-3 space-y-1.5"
                            >
                                <button
                                    type="button"
                                    className={`${BUTTON_PRIMARY} w-full`}
                                    onClick={() => setSelected("")}
                                >
                                    <Plus size={12} aria-hidden="true" />
                                    {t("emulators.newAvd")}
                                </button>
                                {avds.map((a) => (
                                    <button
                                        type="button"
                                        key={a.name}
                                        aria-current={avd?.name === a.name}
                                        onClick={() => setSelected(a.name)}
                                        className={`flex w-full items-center gap-2 rounded-lg border p-2 text-start focus-visible:outline-2 focus-visible:outline-primary ${avd?.name === a.name ? "bg-primary/5 border-primary/30" : "bg-black/20 border-zinc-800/50"}`}
                                    >
                                        <StatusDot state={a.state} />
                                        <span className="min-w-0">
                                            <bdi className="block truncate text-[11px] font-bold text-zinc-200">
                                                {a.name}
                                            </bdi>
                                            <span className="block text-[10px] text-zinc-400">
                                                {t(`emulators.state.${a.state}`)} · {versionLabel(a)}
                                            </span>
                                        </span>
                                    </button>
                                ))}
                            </nav>
                            <div className="min-w-0 flex-1 overflow-y-auto custom-scrollbar p-4">
                                {avd ? (
                                    <AvdDetail key={avd.name} avd={avd} onSelect={setSelected} {...pane} />
                                ) : (
                                    <CreateForm {...pane} onCreated={setSelected} />
                                )}
                            </div>
                        </div>
                    ) : (
                        <div className="min-h-0 flex-1 overflow-y-auto custom-scrollbar p-4">
                            {tab === "images" ? <Images {...pane} /> : <Backups {...pane} />}
                        </div>
                    )}
                </div>
            </div>
            {dialog && <ConfirmDialog key={dialog.message} dialog={dialog} onClose={() => setDialog(null)} />}
        </>
    );
}
