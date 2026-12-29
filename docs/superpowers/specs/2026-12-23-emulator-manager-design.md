# Android Emulator Manager: design

Status: approved 2026-12-23 (Approach A, Quick Boot default, project-independent). Extended the same day: reversible optimization, two-attempt recovery limit, backups.

## Intent
ScrcpyGUI becomes the single place to discover, run, recover, tune and edit Android emulators, for any Android project. People use the GUI; Maestro and AI agents use the CLI, also while the GUI is closed. Project-specific emulator scripts become unnecessary.

## Approaches
- **A (chosen): shared Rust module + console program `scrcpy-emu`.** One set of logic; one more exe in the installer.
- B: subcommands in the GUI exe. Rejected: a Windows GUI-subsystem exe has no reliable console output or exit code.
- C: bundle the PowerShell scripts. Rejected: Windows-only, project-specific, hard to extend.

## Non-goals
Running Maestro, test flows, reports, app package lists or project ports built into the tool. Editing other projects. Physical-device management.

## Behaviour
**Discovery.** SDK: `--sdk`, `ANDROID_HOME`, `ANDROID_SDK_ROOT`, SDK inferred from `emulator`/`adb` on PATH, OS default location. A candidate counts only if it exists and contains `emulator/` or `platform-tools/`; a stale variable is skipped. AVD home: `ANDROID_AVD_HOME`, `ANDROID_USER_HOME/avd`, `ANDROID_EMULATOR_HOME/avd`, `~/.android/avd`, same rule. Child processes receive the resolved paths.

**Boot.** Quick Boot is the default, but only when it cannot lose data. A quick-boot snapshot contains the disk, so loading one older than the disk rolls user data back. On a clean stop the tool saves `default_boot`, then records the snapshot and disk timestamps in `<avd>/scrcpy-emu.json`. It quick boots only if both still match; otherwise it cold boots, which keeps all data. A failed quick boot falls back to a cold boot automatically.

**Recovery.** `start` is idempotent. Healthy: returns at once. Booting: waits. Hung or offline: ends only that AVD's processes and boots cold. At most two automatic recovery launches follow a failed launch or a hung emulator; then it stops trying, leaves nothing half-started and reports the log path. A cross-process lock per AVD prevents duplicates.

**Modes.** Headless (no window at all) or windowed. Asking for the other mode restarts cleanly.

**Data safety.** Rename, clone, delete, edit, wipe and image change require a stopped emulator. Delete, wipe, image change, storage shrink, snapshot restore, snapshot delete and image uninstall need `--yes` in the CLI and a dialog in the GUI. Rename and clone keep user data and named snapshots. After an edit the next boot is cold.

**Backup and rollback.** Every operation that can lose AVD data first makes a backup in `<avdHome>/.scrcpy-emu-backups/<id>/` and restores it by itself if the operation fails. Delete and wipe move the files there (instant, no extra space at that moment); edit saves `config.ini`; snapshot restore and snapshot delete copy the disks and snapshots, after a free-space check, with the emulator stopped. Backups are never removed automatically: the user lists, restores or deletes them, and sees their size. System images are exempt because they can be downloaded again.

**Optimization.** `optimize on` records the original value of every setting and which packages it disabled, before changing anything. `optimize off` restores exactly those, including settings that were unset. A second `on` never overwrites the recorded originals.

**Physical devices.** Every adb call carries `-s emulator-<port>` from an identified emulator process. A phone is never targeted, and there is no fallback. `start --exclusive` refuses (exit 4) while any other adb device is attached.

**Maestro.** Stays independent. `start`/`status --json` return the serial, adb port and ready-made `maestroArgs`.

**GUI.** A compact panel below Flash / Push Files, plus a Manage dialog. Open Screen selects the emulator and starts the normal scrcpy session. Existing visual language and i18n.

## Left to the builder
Dialog layout inside the existing visual language; internal helper structure.

## Amendment 2026-12-24 (v4.2.0, requested by the user)

Where this differs from the text above, this section wins.

- **Headless only.** Every launch (start, restart, both recoveries, snapshot restarts) uses `-no-window -no-audio`. The windowed option is gone from the GUI and the CLI. An emulator that another program opened with a window is reported as `windowed` and left alone by `start`; `restart` brings it back headless.
- **scrcpy is the only screen.** GUI "Open Screen" and `scrcpy-emu screen NAME` open the mirror of a running emulator. Opening or closing a mirror never starts, restarts or stops the emulator.
- **One name.** The exact AVD name is shown in the Device Hub, the emulator panel, the scrcpy window title and the console. It is read from the running emulator process on every poll, so a rename shows at the next refresh.
- **Former names.** `rename` records the old name in the AVD folder. Non-destructive `scrcpy-emu` commands still accept it; destructive ones need the current name.
