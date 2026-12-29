# Emulator CLI (`scrcpy-emu`)

`scrcpy-emu` manages Android emulators (AVDs) from a terminal, a script or an AI agent. It does everything the Emulator Manager in ScrcpyGUI does, and ScrcpyGUI does not have to be running. It needs an Android SDK with the emulator and platform tools.

## Where it is

The installer puts it next to the app. It is **not** added to `PATH`, so call it by its full path.

| System | Path |
| --- | --- |
| Windows (installer) | `%LOCALAPPDATA%\ScrcpyGUI\scrcpy-emu.exe` |
| Built from source | `src-tauri/target/release/scrcpy-emu` |

```powershell
$emu = "$env:LOCALAPPDATA\ScrcpyGUI\scrcpy-emu.exe"
& $emu list
```

```bash
# Git Bash
emu="$(cygpath -u "$LOCALAPPDATA")/ScrcpyGUI/scrcpy-emu.exe"
"$emu" list
```

The examples below write `scrcpy-emu` for that path.

## Commands

Options for every command:

| Option | Meaning |
| --- | --- |
| `--json` | Print exactly one JSON object on stdout. Progress messages go to stderr. |
| `--sdk PATH` | Android SDK folder. Detected if not given. |
| `--avd-home PATH` | Folder that holds the virtual devices. Detected if not given. |

### Look

| Command | Does |
| --- | --- |
| `list` | Every virtual device and its state. |
| `status NAME` | Exit 0 if the emulator is running and healthy, 3 otherwise. |
| `doctor` | The SDK, AVD and tool paths in use, and anything wrong. |
| `images` | Installed system images. |
| `images --available` | Everything the SDK repository offers. |

### Run

| Command | Does |
| --- | --- |
| `start NAME` (alias `ensure`) | Start it and wait until Android has booted. Returns at once if it is already healthy, and recovers one that hangs. |
| `stop NAME [--no-save]` | Save a quick boot snapshot and stop. `--no-save` skips the snapshot. |
| `restart NAME` | Stop and start again. |
| `screen NAME` | Show and control a running emulator in a scrcpy window. |
| `optimize NAME on\|off` | `on` turns off animations, keeps the screen awake and locks rotation. `off` restores the original settings. |

Flags of `start` and `restart`:

| Flag | Meaning |
| --- | --- |
| `--cold` | Skip the quick boot snapshot. |
| `--port N` | Even console port. adb uses `emulator-N` and port `N+1`. |
| `--gpu MODE` | Passed to the emulator as `-gpu`. Default: the device's setting, else `host`. |
| `--reverse PORTS` | Comma separated ports to `adb reverse` into the guest. |
| `--exclusive` | Refuse while any other adb device is attached. |
| `--timeout SECS` | Time to wait for each boot attempt. Default 180. |

`optimize NAME on` also takes `--disable-packages A,B` and `--enable-packages A,B`.

### Headless, and how to see the screen

Every emulator this tool starts, restarts or recovers is headless: the Android emulator's own window is never opened. One that another program opened with a window is reported as `windowed` and left alone by `start`; `restart` brings it back headless.

To look at it, or to do something by hand such as signing in to a Google account:

```bash
scrcpy-emu start MyDevice
scrcpy-emu screen MyDevice
```

`screen` opens a scrcpy window titled with the device name and returns. It never starts, stops or restarts the emulator: if it is not running and healthy, the exit code is 3. A second call reports `already open` instead of opening another window. Closing the window leaves the emulator running. Sound needs Android 13 or later.

It needs scrcpy: the copy ScrcpyGUI downloaded, a `scrcpy-bin` folder next to `scrcpy-emu`, or one on `PATH`. With `--json`, `data` is `{"name","serial","pid","alreadyOpen"}`.

### Change virtual devices

The emulator must be stopped.

| Command | Does |
| --- | --- |
| `create NAME --image PKG` | New device. Optional: `--ram MB` (2048), `--cores N` (4), `--resolution WxH` (1080x2400), `--density DPI` (420), `--storage MB` (6144), `--gpu MODE` (auto). |
| `rename OLD NEW` | Rename. User data and snapshots stay. |
| `clone SOURCE NEW` | Copy, including data and snapshots. |
| `edit NAME [--ram] [--cores] [--resolution] [--density] [--storage] [--gpu] [--image PKG] [--yes]` | Change only the given settings. |
| `wipe NAME --yes` | Factory reset. |
| `delete NAME --yes` | Remove the device. |

A renamed device still answers to its former names in `status`, `start`, `screen`, `stop`, `restart`, `optimize`, `snapshot list` and `snapshot save`, with `OLD was renamed to NEW` on stderr. A device that has that name now always wins. The other commands need the current name, and so do scripts that call `emulator -avd` themselves.

Names may use letters, digits, `.`, `_` and `-`, and may not start with `.` or `-`. The emulator may raise a small `--ram` value to the minimum of the system image.

### Snapshots, backups and images

| Command | Does |
| --- | --- |
| `snapshot list NAME` | Snapshots of the device. |
| `snapshot save NAME SNAP` | Save one. The emulator must be running. |
| `snapshot restore NAME SNAP --yes` | Go back to it. The emulator is left running. |
| `snapshot delete NAME SNAP --yes` | Delete it. A running emulator is stopped and started again. |
| `backup list [NAME]` | Backups, newest first, with sizes. |
| `backup restore ID --yes` | Put a backup back. The device must be stopped. |
| `backup delete ID --yes` | Delete a backup for good. |
| `image install PKG --yes` | Download a system image and accept its licence. |
| `image uninstall PKG --yes` | Remove an image that no device uses. |

An image package looks like `system-images;android-35;google_apis;x86_64`. Quote it: `;` ends a command in most shells.

`default_boot` is the quick boot snapshot. It is listed, but you cannot save or restore it by name.

## What erases data

These need `--yes`. Without it nothing changes, the exit code is 5 and the message says what would be lost.

- `wipe` and `delete`.
- `edit --image`, and `edit --storage` with any new value, larger or smaller. Android cannot resize or re-base an existing data partition, so both erase apps, files and snapshots.
- `snapshot restore` (loses what changed since the snapshot) and `snapshot delete`.
- `backup restore` (replaces the current data and settings) and `backup delete`.

`rename`, `clone` and the other `edit` settings keep user data.

## Backups

Everything above that can lose device data first makes a backup, and puts it back by itself if the operation fails. They live in `.scrcpy-emu-backups` inside the AVD folder.

- **They are never deleted automatically.** Check them from time to time.
- **They can be large.** A wipe or delete moves files, so it takes no extra space at that moment. A snapshot restore or delete copies the disks and snapshots, which was 6 to 12 GB per operation on a device with two or three snapshots.
- A restore brings the matching system image setting back with the data. It is refused if that image is no longer installed.

```bash
scrcpy-emu backup list
scrcpy-emu backup delete <ID> --yes
```

If an operation was interrupted, `doctor` names the leftover and its folder.

## Quick boot and cold boot

A quick boot resumes a saved snapshot, which includes the disk. Loading a snapshot that is older than the disk would undo newer data, so `start` quick boots only when it cannot lose anything:

- the last stop was a clean `stop` of a healthy emulator that saved the snapshot, and
- neither the disk nor the device's configuration changed since.

In every other case it cold boots, which keeps all data and takes longer. This includes a first start, a start after `edit`, after `stop --no-save`, after a crash, and after the emulator was run by another tool. A quick boot that fails falls back to a cold boot. A cold boot is normal, not an error.

A start that fails is retried at most twice with a cold boot.

## Physical devices

The tool never touches a phone. Every adb call names one emulator serial (`-s emulator-PORT`) that it took from an emulator process it identified. There is no fallback to "whatever device is attached".

Your own commands need the same care: always pass the serial that `start` or `status` returned.

`start NAME --exclusive` refuses (exit 4) while any other adb device is attached, phone or emulator. Use it before running a tool that might pick a device by itself.

## Output and exit codes

`scrcpy-emu --json list`:

```json
{"ok":true,"data":[{"name":"MyDevice","state":"stopped","mode":null,"serial":null,"adbPort":null,"pid":null,"androidVersion":"15","apiLevel":"35","abi":"x86_64","tag":"google_apis","path":"C:\\Users\\you\\.android\\avd\\MyDevice.avd","imagePackage":"system-images;android-35;google_apis;x86_64","imageInstalled":true,"quickBootReady":true,"optimized":false,"maestroArgs":null,"config":{"ramMb":2048,"cores":4,"width":1080,"height":2400,"density":420,"storageMb":6144,"gpu":"auto"}}]}
```

`state` is `stopped`, `booting`, `running` or `unhealthy`.

`scrcpy-emu --json start MyDevice`:

```json
{"ok":true,"data":{"avd":{"name":"MyDevice","state":"running","mode":"headless","serial":"emulator-5554","adbPort":5555,"pid":1234,"androidVersion":"15","apiLevel":"35","abi":"x86_64","tag":"google_apis","path":"C:\\Users\\you\\.android\\avd\\MyDevice.avd","imagePackage":"system-images;android-35;google_apis;x86_64","imageInstalled":true,"quickBootReady":false,"optimized":false,"maestroArgs":["--host","localhost","--port","5555","--device","localhost:5555"],"config":{"ramMb":2048,"cores":4,"width":1080,"height":2400,"density":420,"storageMb":6144,"gpu":"auto"}},"alreadyRunning":false,"boot":"quick","recovered":false,"seconds":12.3}}
```

`boot` is `quick`, `cold`, or `null` when it was already running.

A failure prints:

```json
{"ok":false,"error":{"code":"usage","message":"no AVD named 'Nope' in C:\\Users\\you\\.android\\avd"}}
```

| Exit code | `code` | Meaning |
| --- | --- | --- |
| 0 | | Success. |
| 1 | `failed` | The operation failed. |
| 2 | `usage` | Wrong arguments, unknown name, or the device is running when it must be stopped. |
| 3 | `unhealthy` | The emulator is not running or not healthy. |
| 4 | `refused` | Refused for safety, such as `--exclusive` with another device attached, or uninstalling an image in use. |
| 5 | `needs_confirmation` | Add `--yes` if you accept what the message says. |

## Maestro example

[Maestro](https://maestro.mobile.dev/) is a separate tool. `start` returns `maestroArgs`, the options that point Maestro at exactly this emulator. Put them before `test`.

`flow.yaml`:

```yaml
appId: com.android.settings
---
- launchApp
- assertVisible: "Network.*"
```

PowerShell:

```powershell
$emu = "$env:LOCALAPPDATA\ScrcpyGUI\scrcpy-emu.exe"
$started = & $emu --json start MyDevice | ConvertFrom-Json
if (-not $started.ok) { throw $started.error.message }
$target = $started.data.avd.maestroArgs
& maestro @target test flow.yaml
$result = $LASTEXITCODE
& $emu stop MyDevice
exit $result
```

Bash (needs Python to read the JSON; on Windows set `MAESTRO=maestro.cmd` and `PYTHON=python`):

```bash
emu="${EMU:-scrcpy-emu}"
out=$("$emu" --json start MyDevice) || { echo "$out"; exit 1; }
target=$(echo "$out" | "${PYTHON:-python3}" -c 'import json,sys; print(*json.load(sys.stdin)["data"]["avd"]["maestroArgs"])' | tr -d '\r')
"${MAESTRO:-maestro}" $target test flow.yaml
result=$?
"$emu" stop MyDevice
exit $result
```
