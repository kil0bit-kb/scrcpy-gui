import { useRef, useEffect, useState, memo } from 'react';
import { Terminal, Trash2, Download } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { useI18n } from '../i18n';

interface LogPanelProps {
    logs: string[];
    onClear: () => void;
    onAddLog?: (msg: string) => void;
    onRunCommand?: (cmd: string) => void;
}

const LogPanel = memo(({ logs, onClear, onAddLog, onRunCommand }: LogPanelProps) => {
    const { t } = useI18n();
    const containerRef = useRef<HTMLDivElement>(null);
    const [isLive, setIsLive] = useState(false);
    const [command, setCommand] = useState("");

    useEffect(() => {
        if (containerRef.current) {
            containerRef.current.scrollTop = containerRef.current.scrollHeight;
        }
        if (logs.length > 0) {
            setIsLive(true);
            const timer = setTimeout(() => setIsLive(false), 2000);
            return () => clearTimeout(timer);
        }
    }, [logs.length]); // Only trigger scroll on length change

    const handleKeyDown = (e: React.KeyboardEvent) => {
        if (e.key === 'Enter' && command.trim()) {
            onRunCommand?.(command.trim());
            setCommand("");
        }
    };

    // Each line keeps the time it arrived. Updates only drop lines from the head and append, so the
    // longest tail of the old list that starts the new one is what survived.
    const stamped = useRef<{ logs: string[]; times: string[] }>({ logs: [], times: [] });
    if (stamped.current.logs !== logs) {
        const old = stamped.current;
        let dropped = 0;
        while (dropped < old.logs.length && !old.logs.slice(dropped).every((line, i) => line === logs[i])) dropped++;
        const kept = old.times.slice(dropped);
        const now = new Date().toLocaleTimeString([], { hour12: false, hour: '2-digit', minute: '2-digit', second: '2-digit' });
        stamped.current = { logs, times: logs.map((_, i) => kept[i] ?? now) };
    }

    return (
        <div className="card-surface rounded-2xl flex-[1_0_220px] min-h-[220px] overflow-hidden font-mono flex flex-col relative selection:bg-primary/30 selection:text-(--text-base)">
            {/* Top Bar */}
            <div className="px-4 py-2.5 border-b border-(--card-border) bg-(--card-inset) flex justify-between items-center shrink-0">
                <div className="flex items-center gap-3">
                    <Terminal size={12} className="text-primary" />
                    <div className="flex items-center gap-2">
                        <span className="font-black text-(--text-muted) tracking-[0.2em] uppercase text-[9px]">{t('logPanel.systemConsole')}</span>
                        <div className={`w-1.5 h-1.5 rounded-full transition-all duration-500 ${isLive ? 'bg-primary shadow-[0_0_8px_color-mix(in_srgb,var(--primary)_80%,transparent)]' : 'bg-(--border-base)'}`} />
                    </div>
                </div>
                <div className="flex gap-2 shrink-0">
                    <button
                        onClick={async () => {
                            const storageData: Record<string, string> = {};
                            for (let i = 0; i < localStorage.length; i++) {
                                const key = localStorage.key(i);
                                if (key) storageData[key] = localStorage.getItem(key) || "";
                            }

                            const data = {
                                timestamp: new Date().toISOString(),
                                localStorage: storageData,
                                logs: logs
                            };

                            try {
                                const fileName = `scrcpy-gui-logs-${Date.now()}.json`;
                                await invoke('save_report', {
                                    content: JSON.stringify(data, null, 2),
                                    name: fileName
                                });
                                if (onAddLog) {
                                    onAddLog(t('logPanel.diagnosticReportSaved', { fileName }));
                                } else {
                                    alert(t('logPanel.reportSavedAlert', { fileName }));
                                }
                            } catch (e) {
                                console.error("Export failed:", e);
                            }
                        }}
                        className="flex items-center gap-1.5 text-[9px] font-black uppercase text-(--text-muted) transition-all px-2 py-1 rounded-md active:scale-95 focus-visible:outline-2 focus-visible:outline-[color-mix(in_srgb,var(--primary)_50%,var(--text-base))] hover:text-[color-mix(in_srgb,var(--primary)_50%,var(--text-base))] hover:bg-primary/10"
                        title={t('logPanel.reportTitle')}
                    >
                        <Download size={10} className="text-primary" />
                        {t('logPanel.report')}
                    </button>
                    <button
                        onClick={onClear}
                        className="group flex items-center gap-1.5 text-[9px] font-black uppercase text-(--text-muted) transition-all px-2 py-1 rounded-md active:scale-95 focus-visible:outline-2 focus-visible:outline-[color-mix(in_srgb,var(--primary)_50%,var(--text-base))] hover:text-[color-mix(in_srgb,var(--color-red-500)_60%,var(--text-base))] hover:bg-red-500/10"
                    >
                        <Trash2 size={10} className="text-primary group-hover:text-red-500" />
                        {t('logPanel.clear')}
                    </button>
                </div>
            </div>

            {/* Terminal Body */}
            <div ref={containerRef} className="flex-1 overflow-y-auto p-4 pt-2 custom-scrollbar bg-[radial-gradient(circle_at_top_left,color-mix(in_srgb,var(--primary)_3%,transparent),transparent)]">
                {logs.length === 0 ? (
                    <div className="h-full flex items-center justify-center">
                        <span className="text-[10px] text-(--text-muted) font-bold uppercase tracking-widest">{t('logPanel.waitingForSequence')}</span>
                    </div>
                ) : (
                    <div className="space-y-1">
                        {logs.map((log, i) => (
                            <div key={i} className="flex gap-3 text-[11px] leading-relaxed py-0.5 border-l border-(--card-border) hover:border-primary/30 transition-colors pl-3">
                                <span className="text-(--text-muted) font-bold shrink-0 tabular-nums">
                                    {stamped.current.times[i]}
                                </span>
                                <span className="text-(--text-base) break-all">{log}</span>
                            </div>
                        ))}
                    </div>
                )}
            </div>

            {/* Terminal Input */}
            <div className="px-4 py-2 border-t border-(--card-border) bg-(--card-inset) focus-within:border-[color-mix(in_srgb,var(--primary)_50%,var(--text-base))] flex items-center gap-2 shrink-0">
                <span className="text-primary font-bold text-[11px] select-none">$</span>
                <input
                    type="text"
                    value={command}
                    onChange={(e) => setCommand(e.target.value)}
                    onKeyDown={handleKeyDown}
                    placeholder={t('logPanel.terminalPlaceholder')}
                    className="flex-1 bg-transparent border-none outline-none text-[11px] text-(--text-base) caret-primary placeholder:text-(--text-muted) font-mono"
                />
            </div>

            {/* Bottom Glow */}
            <div className="absolute inset-x-0 bottom-0 h-px bg-gradient-to-r from-transparent via-primary/20 to-transparent pointer-events-none" />
        </div>
    );
});

export default LogPanel;
