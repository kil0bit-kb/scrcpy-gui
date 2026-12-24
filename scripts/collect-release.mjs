// npm's "posttauri" hook: keeps release/ holding only the newest NSIS installer,
// and removes build output that cargo and tauri can never reuse.
import { copyFileSync, mkdirSync, readdirSync, realpathSync, rmSync, statSync, utimesSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const WEEK = 7 * 24 * 60 * 60 * 1000;
const OUR_CRATES = ['scrcpy_gui_v3', 'scrcpy_gui_v3_lib', 'scrcpy_emu', 'build_script_build'];

const list = (dir) => {
  try { return readdirSync(dir, { withFileTypes: true }); } catch { return []; }
};
const sizeOf = (path) => {
  const stat = statSync(path);
  return stat.isDirectory() ? list(path).reduce((sum, e) => sum + sizeOf(join(path, e.name)), 0) : stat.size;
};
const byAge = (dir, pattern) => list(dir)
  .filter((e) => e.isFile() && pattern.test(e.name))
  .map((e) => ({ name: e.name, stat: statSync(join(dir, e.name)) }))
  .sort((a, b) => b.stat.mtimeMs - a.stat.mtimeMs);

export function collect(root) {
  let removed = 0;
  let freed = 0;
  // Cleanup never fails a build: what is locked stays for next time.
  const remove = (path) => {
    try {
      const size = sizeOf(path);
      // Fingerprint first: a half-deleted unit must look stale to cargo, not fresh.
      rmSync(join(path, 'fingerprint'), { recursive: true, force: true });
      rmSync(path, { recursive: true, force: true });
      removed += 1;
      freed += size;
    } catch { /* locked or already gone */ }
  };
  const removeSuperseded = (items, margin) => {
    const newest = {};
    for (const { kind, age } of items) newest[kind] = Math.max(age, newest[kind] ?? 0);
    for (const { kind, age, path } of items) if (newest[kind] - age > margin) remove(path);
  };

  const target = join(root, 'src-tauri/target');
  const bundle = join(target, 'release/bundle');
  const [newest] = byAge(join(bundle, 'nsis'), /-setup\.exe$/);
  // --no-bundle builds and non-Windows hosts have no installer.
  if (newest) {
    const release = join(root, 'release');
    const dest = join(release, newest.name);
    mkdirSync(release, { recursive: true });
    const old = statSync(dest, { throwIfNoEntry: false });
    // 1s tolerance: utimes does not round-trip sub-millisecond mtimes.
    if (old?.size !== newest.stat.size || Math.abs(old.mtimeMs - newest.stat.mtimeMs) >= 1000) {
      copyFileSync(join(bundle, 'nsis', newest.name), dest);
      utimesSync(dest, newest.stat.atime, newest.stat.mtime);
      console.log(`Installer copied to ${dest}`);
    }
    if (statSync(dest).size === newest.stat.size) {
      // Only our own installer names: anything else in release/ may be the user's.
      for (const { name } of byAge(release, /^ScrcpyGUI_.*-setup\.exe$/)) if (name !== newest.name) remove(join(release, name));
      for (const dir of [join(bundle, 'nsis'), join(bundle, 'msi')]) {
        for (const { name } of byAge(dir, /^ScrcpyGUI_/).slice(1)) remove(join(dir, name));
      }
    }
  }

  for (const [profile, margin] of [['release', 0], ['debug', WEEK]]) {
    try {
      // Only our package: every other folder under build/ is the dependency cache.
      const dir = join(target, profile, 'build/scrcpy-gui-v3');
      const units = [];
      for (const { name } of list(dir)) {
        const fingerprint = join(dir, name, 'fingerprint');
        const files = list(fingerprint).map((e) => e.name);
        const entry = files.find((f) => f !== 'invoked.timestamp');
        if (!entry) continue;
        units.push({
          kind: entry.replace(/^(dep|output)-/, '').replace(/\.json$/, ''),
          age: Math.max(...files.map((f) => statSync(join(fingerprint, f)).mtimeMs)),
          path: join(dir, name),
        });
      }
      removeSuperseded(units, margin);
    } catch { /* another build is changing the folder */ }
  }

  try {
    const dir = join(target, 'debug/incremental');
    removeSuperseded(list(dir)
      .map(({ name }) => ({ kind: name.slice(0, name.lastIndexOf('-')), path: join(dir, name) }))
      .filter(({ kind }) => OUR_CRATES.includes(kind))
      .map((item) => ({ ...item, age: statSync(item.path).mtimeMs })), WEEK);
  } catch { /* another build is changing the folder */ }

  if (removed) console.log(`Removed ${removed} old build outputs, freed ${(freed / 1e6).toFixed(0)} MB`);
}

// realpath: Windows may pass the script path with another drive-letter case.
const self = fileURLToPath(import.meta.url);
if (process.argv[1] && realpathSync.native(process.argv[1]) === realpathSync.native(self)) {
  collect(fileURLToPath(new URL('..', import.meta.url)));
}
