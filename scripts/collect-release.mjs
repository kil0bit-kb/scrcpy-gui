// Keeps release/ holding only the newest NSIS installer; runs as npm's "posttauri" hook.
import { copyFileSync, existsSync, mkdirSync, readdirSync, rmSync, statSync, utimesSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('..', import.meta.url));
const nsis = join(root, 'src-tauri/target/release/bundle/nsis');
const names = existsSync(nsis) ? readdirSync(nsis).filter((f) => f.endsWith('-setup.exe')) : [];
if (!names.length) process.exit(0); // --no-bundle builds and non-Windows hosts have none

const [newest] = names.map((name) => ({ name, stat: statSync(join(nsis, name)) })).sort((a, b) => b.stat.mtimeMs - a.stat.mtimeMs);
const release = join(root, 'release');
const dest = join(release, newest.name);
mkdirSync(release, { recursive: true });
const old = existsSync(dest) ? statSync(dest) : null;
// 1s tolerance: utimes does not round-trip sub-millisecond mtimes.
if (old?.size !== newest.stat.size || Math.abs(old.mtimeMs - newest.stat.mtimeMs) >= 1000) {
  copyFileSync(join(nsis, newest.name), dest);
  utimesSync(dest, newest.stat.atime, newest.stat.mtime);
  console.log(`Installer copied to ${dest}`);
}
// Only our own installer names: anything else in release/ may be the user's.
for (const f of readdirSync(release)) {
  if (f !== newest.name && /^ScrcpyGUI_.*-setup\.exe$/.test(f)) rmSync(join(release, f));
}
