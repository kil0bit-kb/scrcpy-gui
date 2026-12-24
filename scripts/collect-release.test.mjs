// @vitest-environment node
import { existsSync, mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterEach, expect, test } from 'vitest';
import { collect } from './collect-release.mjs';

const roots = [];
afterEach(() => roots.splice(0).forEach((r) => rmSync(r, { recursive: true, force: true })));

const DAY = 24 * 60 * 60;
function tree() {
  const root = mkdtempSync(join(tmpdir(), 'collect-'));
  roots.push(root);
  const at = (path) => join(root, path);
  const file = (path, daysOld = 0) => {
    mkdirSync(dirname(at(path)), { recursive: true });
    writeFileSync(at(path), path);
    const time = Date.now() / 1000 - daysOld * DAY;
    utimesSync(at(path), time, time);
  };
  return { root, at, file, has: (path) => existsSync(at(path)) };
}

test('removes only superseded units of our own package', () => {
  const { root, file, has } = tree();
  const unit = (profile, hash, kind, daysOld, pkg = 'scrcpy-gui-v3') => {
    const dir = `src-tauri/target/${profile}/build/${pkg}/${hash}`;
    for (const name of [kind, `${kind}.json`, `dep-${kind}`, 'invoked.timestamp']) file(`${dir}/fingerprint/${name}`, daysOld);
    file(`${dir}/out/artifact`, daysOld);
    return dir;
  };
  const kept = [
    unit('release', 'new', 'lib-x', 0),
    unit('release', 'only', 'bin-scrcpy-emu', 30),
    unit('release', 'dep-old', 'lib-serde', 30, 'serde'),
    unit('release', 'dep-new', 'lib-serde', 0, 'serde'),
    unit('debug', 'check', 'lib-x', 0),
    unit('debug', 'build', 'lib-x', 0.1),
    'src-tauri/target/debug/build/scrcpy-gui-v3/unreadable',
    'src-tauri/target/debug/incremental/scrcpy_emu-new',
    'src-tauri/target/debug/incremental/serde-old',
    'src-tauri/target/debug/incremental/serde-new',
  ];
  const gone = [unit('release', 'old', 'lib-x', 0.01), unit('debug', 'stale', 'lib-x', 8)];
  file('src-tauri/target/debug/build/scrcpy-gui-v3/unreadable/out/artifact', 30);
  const incremental = (name, daysOld) => {
    const dir = `src-tauri/target/debug/incremental/${name}`;
    file(`${dir}/data`);
    const time = Date.now() / 1000 - daysOld * DAY;
    utimesSync(join(root, dir), time, time);
    return dir;
  };
  incremental('scrcpy_emu-new', 0);
  gone.push(incremental('scrcpy_emu-old', 8));
  incremental('serde-new', 0);
  incremental('serde-old', 30);

  collect(root);

  for (const path of kept) expect(has(path), path).toBe(true);
  for (const path of gone) expect(has(path), path).toBe(false);
});

test('copies the newest installer and prunes only older ones of ours', () => {
  const { root, file, has } = tree();
  const nsis = 'src-tauri/target/release/bundle/nsis';
  const msi = 'src-tauri/target/release/bundle/msi';
  file(`${nsis}/ScrcpyGUI_1.0.0_x64-setup.exe`, 2);
  file(`${nsis}/ScrcpyGUI_1.0.1_x64-setup.exe`);
  file(`${msi}/ScrcpyGUI_1.0.0_x64_en-US.msi`, 2);
  file(`${msi}/ScrcpyGUI_1.0.1_x64_en-US.msi`);
  file('release/ScrcpyGUI_1.0.0_x64-setup.exe', 2);
  file('release/notes.txt', 9);

  collect(root);

  expect(has('release/ScrcpyGUI_1.0.1_x64-setup.exe')).toBe(true);
  expect(has('release/ScrcpyGUI_1.0.0_x64-setup.exe')).toBe(false);
  expect(has('release/notes.txt')).toBe(true);
  expect(has(`${nsis}/ScrcpyGUI_1.0.1_x64-setup.exe`)).toBe(true);
  expect(has(`${nsis}/ScrcpyGUI_1.0.0_x64-setup.exe`)).toBe(false);
  expect(has(`${msi}/ScrcpyGUI_1.0.1_x64_en-US.msi`)).toBe(true);
  expect(has(`${msi}/ScrcpyGUI_1.0.0_x64_en-US.msi`)).toBe(false);
});

test('does nothing when the folders are missing', () => {
  const { root, has } = tree();
  expect(() => collect(root)).not.toThrow();
  expect(has('release')).toBe(false);
});
