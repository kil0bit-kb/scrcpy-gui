import { Github, Youtube, Globe, Heart, Coffee } from 'lucide-react';
import { useI18n } from '../i18n';

const TECH = [
    ['core', 'scrcpy', 'https://github.com/Genymobile/scrcpy'],
    ['client', 'Tauri', 'https://tauri.app/'],
    ['ui', 'React', 'https://react.dev/'],
    ['assets', 'Lucide', 'https://lucide.dev/'],
] as const;

export default function Footer({ version }: { version: string }) {
    const { t } = useI18n();
    return (
        <footer className="w-full p-6 mt-4 glass border-t border-zinc-800 bg-zinc-900/80 backdrop-blur-md flex flex-col items-center justify-center space-y-4">
            <h3 className="text-xs font-black uppercase tracking-widest text-zinc-500">{t('footer.aboutScrcpyGui')}</h3>

            <div className="flex gap-8">
                <a href="https://github.com/kil0bit-kb" target="_blank" rel="noopener noreferrer" className="flex flex-col items-center gap-1 group">
                    <Github size={16} className="text-zinc-600 group-hover:text-white transition-colors" />
                    <span className="text-[9px] font-bold text-zinc-600 group-hover:text-white uppercase tracking-wider">{t('footer.github')}</span>
                </a>
                <a href="https://www.youtube.com/@kilObit" target="_blank" rel="noopener noreferrer" className="flex flex-col items-center gap-1 group">
                    <Youtube size={16} className="text-zinc-600 group-hover:text-white transition-colors" />
                    <span className="text-[9px] font-bold text-zinc-600 group-hover:text-white uppercase tracking-wider">{t('footer.youtube')}</span>
                </a>
                <a href="https://kil0bit.blogspot.com/" target="_blank" rel="noopener noreferrer" className="flex flex-col items-center gap-1 group">
                    <Globe size={16} className="text-zinc-600 group-hover:text-white transition-colors" />
                    <span className="text-[9px] font-bold text-zinc-600 group-hover:text-white uppercase tracking-wider">{t('footer.website')}</span>
                </a>
                <a href="https://www.patreon.com/cw/KB_kilObit" target="_blank" rel="noopener noreferrer" className="flex flex-col items-center gap-1 group">
                    <Coffee size={16} className="text-primary group-hover:text-primary/80 transition-colors animate-pulse" />
                    <span className="text-[9px] font-bold text-primary group-hover:text-primary/80 uppercase tracking-wider">{t('footer.support')}</span>
                </a>
            </div>

            {/* Tech Attributions */}
            <div className="pt-2 flex flex-wrap justify-center gap-x-8 gap-y-1.5 opacity-40 hover:opacity-100 transition-opacity">
                {TECH.map(([key, name, href]) => (
                    <div key={key} className="flex items-baseline gap-1.5">
                        <span className="text-[8px] font-black uppercase text-zinc-500 tracking-tighter">{t(`footer.${key}`)}</span>
                        <a href={href} target="_blank" rel="noopener noreferrer" className="text-[9px] font-black text-zinc-400 hover:text-primary transition-colors hover:underline underline-offset-2">{name}</a>
                    </div>
                ))}
            </div>

            <div className="text-[10px] text-zinc-600 flex items-center gap-1 mt-2">
                {t('footer.appVersion', { version })} <Heart size={10} className="text-red-500 fill-red-500" /> {t('footer.byKb')}
            </div>
        </footer>
    );
}
