# Android Emulator Manager Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:subagent-driven-development. Track with the checkboxes.

**Goal:** Emulator discovery, lifecycle, recovery and AVD management in ScrcpyGUI and in a standalone `scrcpy-emu` CLI.

**Architecture:** Synchronous, Tauri-free Rust module `src-tauri/src/emulator/` in the existing lib crate. Two thin front ends: `src/bin/scrcpy-emu.rs` (clap) and `src/emulator_commands.rs` (Tauri commands via `spawn_blocking`). React panel and dialog on top.

**Tech Stack:** Rust 2021, new crates `clap` 4 (derive) and `sysinfo` only; React, Tailwind, vitest.

**Spec:** `docs/superpowers/specs/2026-12-23-emulator-manager-design.md`

## Global Constraints
- Writable project: `e:\All_WIP\Scrcpy\scrcpy-gui` only. No git commit, push, branch or stash: leave changes in the working tree.
- Never touch the AVDs `ncvt_api35*`, `~/.android/avd`, `emulator-5554`, any phone, `adb kill-server`, or a process you did not start. They are in use by others.
- Live tests set `ANDROID_AVD_HOME` to a folder in the session scratchpad, use an AVD named `zz_emu_test*`, and use port 5580 or higher. `ANDROID_HOME` in this shell is stale (`D:\Android\Sdk`); that is a useful test case. Real SDK: `%LOCALAPPDATA%\Android\Sdk`.
- Image install and uninstall are tested only against an isolated SDK root in the scratchpad, never the real SDK.
- cargo is at `~/.cargo/bin` (not on PATH).
- No project names, app packages or project ports in code or docs of the tool.
- Existing commands, settings and tests keep working. `cargo test`, `npm test`, `npm run lint` pass at the end of each task.
- Keep Linux and macOS compiling: OS-specific code behind `cfg`.

## Contract (all tasks)

`emulator::Error { kind: ErrorKind, message: String }`; exit codes by kind: `Failed` 1, `Usage` 2, `Unhealthy` 3, `Refused` 4, `NeedsConfirmation` 5. Success 0. Progress goes through `&dyn Fn(&str)` (CLI: stderr; GUI: `scrcpy-log` event prefixed `[EMULATOR] `).

CLI with `--json` prints exactly one object on stdout: `{"ok":true,"data":...}` or `{"ok":false,"error":{"code":"unhealthy","message":"..."}}` (codes: failed, usage, unhealthy, refused, needs_confirmation). clap usage errors also exit 2 and honour `--json`.

JSON types (camelCase):
```ts
type AvdState = 'stopped' | 'booting' | 'running' | 'unhealthy';
interface Avd { name; state: AvdState; mode: 'headless'|'windowed'|null; serial: string|null; adbPort: number|null; pid: number|null;
  androidVersion: string|null; apiLevel: string|null; abi: string|null; tag: string|null; path: string; imagePackage: string|null; imageInstalled: boolean;
  quickBootReady: boolean; maestroArgs: string[]|null;
  config: { ramMb: number|null; cores: number|null; width: number|null; height: number|null; density: number|null; storageMb: number|null; gpu: string|null } }
interface SystemImage { package: string; apiLevel: string; androidVersion: string|null; tag: string; tagDisplay: string; abi: string; installed: boolean; path: string|null; sizeMb: number|null; usedBy: string[] }
interface Snapshot { name: string; sizeMb: number; modified: string /* RFC3339 */ }
interface Backup { id: string; avd: string; operation: 'delete'|'wipe'|'edit'|'image'|'snapshot-restore'|'snapshot-delete'|'backup-restore'; created: string /* RFC3339 */; sizeMb: number }
interface Overview { sdkPath: string|null; avdHome: string; avds: Avd[]; images: SystemImage[] /* installed only */; problems: string[] }
interface StartResult { avd: Avd; alreadyRunning: boolean; boot: 'quick'|'cold'|null; recovered: boolean; seconds: number }
```
`maestroArgs` = `["--host","localhost","--port","<adbPort>","--device","localhost:<adbPort>"]`.

CLI commands (global `--json`, `--sdk PATH`, `--avd-home PATH`):
```
list | images [--available] | doctor
status NAME                      exit 0 healthy, 3 otherwise
start NAME [--headless|--window] [--cold] [--port N] [--gpu MODE] [--reverse 8081,3000] [--exclusive] [--timeout SECS=180]   (alias: ensure)
stop NAME [--no-save] | restart NAME [same flags as start]
optimize NAME on|off [--disable-packages a,b] [--enable-packages a,b]
create NAME --image PKG [--ram MB=2048] [--cores N=4] [--resolution WxH=1080x2400] [--density DPI=420] [--storage MB=6144] [--gpu MODE=auto]
rename OLD NEW | clone SRC NEW | delete NAME --yes
edit NAME [--ram] [--cores] [--resolution] [--density] [--storage] [--gpu] [--image PKG] [--yes]
wipe NAME --yes
snapshot list|save|restore|delete NAME [SNAP] [--yes]
backup list [NAME] | backup restore ID --yes | backup delete ID --yes
image install PKG --yes | image uninstall PKG --yes
```

Tauri commands, each `Result<T, String>`, camelCase args: `emu_overview()->Overview`, `emu_start{name,mode:'headless'|'windowed'|null,cold}->StartResult`, `emu_stop{name}`, `emu_restart{name,mode,cold}->StartResult`, `emu_create{name,image,config}`, `emu_rename{name,newName}`, `emu_clone{name,newName}`, `emu_delete{name}`, `emu_edit{name,config,image:string|null,confirmed}`, `emu_wipe{name}`, `emu_snapshots{name}->Snapshot[]`, `emu_snapshot_save|restore|delete{name,snapshot}`, `emu_backups()->Backup[]`, `emu_backup_restore|delete{id}`, `emu_optimize{name,on}`, `emu_available_images()->SystemImage[]`, `emu_image_install|uninstall{package}`. `config` is the partial `Avd.config` object.

## Review Focus
- `out=$(scrcpy-emu start X --json)` must return when boot ends, not when the emulator exits (inherited pipe handles).
- An AVD whose disk moved on after its snapshot must cold boot, never roll back.
- Two simultaneous `start X` calls must give one emulator and two successes.
- An AVD name with `..`, a slash, a space or a leading dash must be rejected before any file operation.
- A phone or a second emulator attached must never receive a command.

---

### Task 1: Discovery and read-only CLI
**Files:** create `src-tauri/src/emulator/{mod,sdk,avd,process}.rs`, `src-tauri/src/bin/scrcpy-emu.rs`; modify `lib.rs` (`pub mod emulator`), `Cargo.toml` (deps, `default-run = "scrcpy-gui-v3"`).
**Produces:** `sdk::Env::discover(sdk: Option<PathBuf>, avd_home: Option<PathBuf>) -> Env`; `avd::list(&Env) -> Vec<Avd>`; `process::find(name) -> Option<EmuProcess{pid, qemu_pid, port, mode, start_time}>`; `avd::validate_name(&str) -> Result<()>`; `overview(&Env)`; `list`, `images`, `doctor`, `status`.

- [ ] Unit tests on temp dirs first: stale env var skipped; candidate order; `.ini` + `config.ini` parsing (`2G`, `10G`, `512 MB`, `2048`, `6442450944` to MB); AVD whose folder is missing gives an entry in `problems`, not a failure; `validate_name` accepts `[A-Za-z0-9._-]+` and rejects empty, `.`, `..`, leading `-` or `.`, slashes and spaces; command-line parsing for `-avd X`, `@X`, `-port N`, `-ports A,B`.
- [ ] Android version from the image's `build.prop` (`ro.system.build.version.release`), API/tag/ABI from `source.properties`, else from the path.
- [ ] Processes via `sysinfo` (names `emulator*`, `qemu-system-*`; `-headless` = headless). Without `-port`, match by `adb -s emulator-N emu avd name` over adb's emulator serials only.
- [ ] Prefer the SDK's adb. Start the server once with null stdio before any captured adb call. Every adb call has a hard timeout.
- [ ] Verify: `scrcpy-emu list --json` in this shell (stale ANDROID_HOME) shows both existing AVDs with the running one identified (read-only).

### Task 2: Start, stop, recovery, optimize
**Files:** create `src-tauri/src/emulator/runtime.rs`; modify the CLI.
**Produces:** `runtime::start(&Env, name, &StartOptions, log) -> Result<StartResult>`, `stop(&Env, name, save: bool, log)`, `restart`, `status`, `optimize`, `is_healthy(&Env, serial)`.

- [ ] Healthy = `get-state` is `device`, `sys.boot_completed` is `1`, `pm path android` starts with `package:`.
- [ ] Lock files (std `File::lock`) in `<temp>/scrcpy-emu/`: one per AVD path for the whole operation, one global from port choice until the port is bound. Free even ports from 5554 to 5682; check both N and N+1.
- [ ] Launch flags: `-avd X -port N -no-boot-anim -no-snapshot-save -gpu G`, headless adds `-no-window -no-audio`, cold adds `-no-snapshot-load`. G = `--gpu`, else config `hw.gpu.mode` unless empty or `auto`, else `host`. First launch: quick if eligible, else cold. Then at most two recovery launches, both cold, the second with `-gpu auto` if G was the default. A hung emulator goes straight to the recovery launches. After the last failure no process of this AVD remains. Unit-test the attempt sequence as a pure function. Log to `<temp>/scrcpy-emu/<avd>.log`.
- [ ] Windows: `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`, try `CREATE_BREAKAWAY_FROM_JOB` and retry without; clear `HANDLE_FLAG_INHERIT` on the CLI's std handles at startup so the emulator and adb server cannot hold a caller's pipe. Unix: own process group.
- [ ] Stop: `sync`, `emu avd snapshot save default_boot` (unless `--no-save`), `emu kill`, wait, force-kill only this AVD's PIDs, then write or delete the `scrcpy-emu.json` marker. Eligibility = marker mtimes equal current mtimes of `snapshots/default_boot/snapshot.pb`, `userdata-qemu.img.qcow2` and `config.ini`. Tests: match, disk newer, config newer, missing marker.
- [ ] Remove `*.lock` in the AVD folder only when no process for that AVD exists.
- [ ] `optimize on` sets the three animation scales 0, `stay_on_while_plugged_in 7`, `screen_off_timeout 2147483647`, `accelerometer_rotation 0`. Before the first change it writes `<avd>/scrcpy-emu-optimize.json` with each original value (`null` = unset) and later the packages it actually disabled (those already disabled are not recorded). A repeated `on` keeps the recorded originals and adds new packages. `off` restores the recorded values (`settings delete` for unset), enables only the recorded packages, reads back to verify, then removes the file; if any restore fails the file stays and the command fails. `off` without a file changes nothing. Packages only from flags, names validated `[A-Za-z0-9._]+`. Live test: record all settings, `on`, `on`, `off`, compare for equality.
- [ ] Live test on a temporary AVD (config copied in shape from an existing `config.ini`, not its disks): cold start, second start is `alreadyRunning`, stop, quick start with a marker file on /sdcard and an app setting preserved, `--no-save` stop then start is cold with data preserved, kill the qemu PID you started then start recovers, two parallel starts, `$(...)` capture returns, headless shows no window.

### Task 3: AVD lifecycle, snapshots, images
**Files:** create `src-tauri/src/emulator/{lifecycle,snapshot,images}.rs`; modify the CLI.
**Produces:** `lifecycle::{create, rename, clone, delete, edit, wipe}`, `snapshot::{list, save, restore, delete}`, `images::{installed, available, install, uninstall}`.

- [ ] `create` writes `<name>.ini` and `<name>.avd/config.ini` directly (no avdmanager or Java). Every mutation validates names, takes the AVD lock, and refuses a running AVD (Usage error).
- [ ] `rename`: move folder, rewrite `<name>.ini` (`path`, `path.rel`), name keys in `config.ini`, and absolute old-folder paths in `hardware-qemu.ini`; refuse an existing target; roll back on failure. `clone`: free-space check, copy into a temporary folder then rename it, skip `*.lock`, `tmpAdbCmds`, logs. Both keep snapshots and make quick boot work again if the live test proves it does, otherwise the next boot is cold and a message says so.
- [ ] `delete` and `wipe` act only on a folder that ends in `.avd`, contains `config.ini` and is not a link. `wipe` removes user data, cache, encryption-key images and snapshots, never `config.ini`.
- [ ] `edit` changes only the given keys and keeps all others and their order. Limits: RAM 512..host RAM, cores 1..host cores, width/height 240..7680, density 80..960, storage 2048+. Image change or smaller storage requires confirmation and wipes. Larger storage: measure on the test AVD whether data survives; if it does not, treat it like shrink.
- [ ] Snapshots: list = folders with `snapshot.pb`; save needs a running AVD; restore on a running AVD uses the console, on a stopped one starts with `-snapshot NAME`; delete works in both states (`qemu-img snapshot -d` on each qcow2 when stopped). `default_boot` is listed but cannot be created or restored by name.
- [ ] Backups (`src-tauri/src/emulator/backup.rs`) as the spec describes, with a `manifest.json` per backup. IDs are validated like AVD names. `backup restore` needs a stopped AVD and first backs up what it replaces; it recreates a deleted AVD and refuses if a different AVD now has the name. Snapshot restore and delete on a running AVD: clean stop, backup, operation, start again if it was running. Backups never appear as AVDs. Unit tests inject a failure in the middle of each operation and assert the AVD folder is byte-identical afterwards.
- [ ] Images via `sdkmanager` if present. It may be the new "Android CLI" wrapper here: check its real syntax with read-only commands first. Installing accepts the licence only with `--yes`. Uninstall refuses an image used by any AVD. Unit-test argument building and output parsing. Live test one real install and uninstall in an isolated SDK root in the scratchpad (copy the existing `licenses/` there, pick the smallest image), and confirm the real SDK's `system-images` is unchanged.
- [ ] Live test each operation on the temporary AVD, booting after rename, clone, edit and wipe.

### Task 4: GUI
**Files:** create `src-tauri/src/emulator_commands.rs`, `src/hooks/useEmulators.ts`, `src/components/Emulators/{EmulatorPanel,EmulatorManager}.tsx` and tests; modify `lib.rs`, `Sidebar.tsx`, `App.tsx`, `src/i18n/locales/*.ts` (all 9).

- [ ] Sidebar gets one optional prop, `emulatorPanel?: React.ReactNode`, rendered as the last child of `<aside>`.
- [ ] Panel: per AVD a status dot plus text, name, Android version, mode and serial; Start (headless or windowed), Stop, Restart, Open Screen; header Refresh and Manage. Poll `emu_overview` every 5 s, never overlapping, paused while the document is hidden. Busy state per AVD; errors through the existing `showAlert`. Empty states: no SDK, no AVDs. The list scrolls inside the panel.
- [ ] Open Screen: `setActiveDevice(serial)` and run the same path as Start Mission with that serial; focuses rather than duplicates if already mirrored.
- [ ] Manager dialog: AVD list, Create, and per AVD Hardware, Snapshots, Rename, Clone, Cold Boot, Wipe, Delete; Images tab with install and uninstall, Backups tab with restore and delete (size and date shown), Optimize on/off for a running AVD. Destructive actions use `ThemedModal` naming the AVD and what is lost. Keyboard: Escape closes, focus is trapped, controls are labelled.
- [ ] Vitest: states render; Start calls `emu_start` with the chosen mode; Delete invokes nothing until confirmed; Open Screen passes the serial; every locale has every `emulators.*` key.

### Task 5: Packaging, docs, end-to-end
- [ ] `docs/emulator-cli.md` (commands, JSON, exit codes, Maestro example); short README and GUIDE entries.
- [ ] `npm run tauri build`; confirm the NSIS installer contains `scrcpy-emu.exe`.
- [ ] End-to-end with the built CLI on a temporary AVD, a real Maestro flow against it using `maestroArgs`, and the real GUI.
- [ ] Remove the temporary AVD; confirm `~/.android/avd` is unchanged apart from use by others.
