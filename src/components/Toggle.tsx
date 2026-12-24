import Tooltip from "./Tooltip";

interface PillSwitchProps {
    checked: boolean;
    label: string;
    danger?: boolean;
    disabled?: boolean;
    onClick?: () => void;
}

export function PillSwitch({ checked, label, danger = false, disabled, onClick }: PillSwitchProps) {
    return (
        <button
            type="button"
            role="switch"
            aria-checked={checked}
            aria-label={label}
            disabled={disabled}
            onClick={onClick}
            className={`w-6 h-3.5 shrink-0 rounded-full p-0.5 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed transition-all duration-300 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-primary ${checked ? (danger ? "bg-red-600" : "bg-primary") : "bg-zinc-800"}`}
        >
            <span
                className={`block w-2.5 h-2.5 rounded-full shadow-sm transition-all duration-300 ${checked ? (danger ? "bg-white translate-x-2.5 rtl:-translate-x-2.5" : "bg-[var(--text-on-primary)] translate-x-2.5 rtl:-translate-x-2.5") : "bg-white translate-x-0"}`}
            />
        </button>
    );
}

interface ToggleProps {
    checked: boolean;
    onChange: (v: boolean) => void;
    icon: React.ElementType;
    label: string;
    tooltip?: string;
    danger?: boolean;
    disabled?: boolean;
    /** Lets a long label take two lines instead of being cut off. */
    wrap?: boolean;
}

export default function Toggle({
    checked,
    onChange,
    icon: Icon,
    label,
    tooltip,
    danger = false,
    disabled,
    wrap,
}: ToggleProps) {
    return (
        // The switch has no handler of its own: its click, keyboard included, bubbles to the row.
        <div
            onClick={() => !disabled && onChange(!checked)}
            className="flex items-center justify-between gap-3 group cursor-pointer py-1 bg-zinc-950/30 rounded-lg px-2 border border-transparent hover:border-zinc-800 transition-all"
        >
            <div className="flex items-center gap-2 min-w-0">
                <div
                    className={`p-1 rounded-md shrink-0 transition-colors ${checked ? (danger ? "bg-red-500/10 text-red-500" : "bg-primary/10 text-primary") : "bg-zinc-800/50 text-zinc-500 group-hover:text-zinc-300"}`}
                >
                    <Icon size={12} />
                </div>
                <div className="flex items-center gap-1.5 min-w-0">
                    <span
                        className={`text-[10px] font-bold uppercase tracking-tight ${wrap ? "leading-tight" : "truncate"} transition-colors ${checked ? (danger ? "text-red-400" : "text-zinc-200") : "text-zinc-500 group-hover:text-zinc-400"}`}
                    >
                        {label}
                    </span>
                    {tooltip && (
                        <div className="shrink-0">
                            <Tooltip text={tooltip} />
                        </div>
                    )}
                </div>
            </div>
            <PillSwitch checked={checked} label={label} danger={danger} disabled={disabled} />
        </div>
    );
}
