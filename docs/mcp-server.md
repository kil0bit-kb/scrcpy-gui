# MCP server

ScrcpyGUI has a built-in [MCP](https://modelcontextprotocol.io/) server, so an AI agent can control the app: devices, mirroring and recording, emulators and settings.

It speaks Streamable HTTP with plain JSON replies at `http://127.0.0.1:<port>/mcp`. The default port is 47821. It is **off by default**, and it only runs while ScrcpyGUI is running and the switch in the **MCP Server** card is on. Closing the window hides the app to the tray, which keeps it running.

## Turning it on

The **MCP Server** card has:

- The on/off switch.
- A status line: `Running` with the address, `Stopped`, or `Error` with the reason (such as a port already in use).
- A clients line: the clients that sent a request in the last five minutes.
- A **Copy MCP Configuration** list (Claude Code, Codex, VS Code, Generic) with a **Copy** button. The copied text contains your real URL and token.

The gear button opens the settings:

- **Port**, 1024 to 65535.
- **Endpoint URL**.
- **Access token**, with show and hide.
- **Regenerate**, which asks first and then replaces the token at once.
- **Allow destructive operations** and **Allow physical devices**, both off by default.

## Connecting a client

Configure the client at user level, so it works from any folder. Replace `<token>` with the token from the settings.

**Claude Code**

```bash
claude mcp add --transport http --scope user scrcpy-gui http://127.0.0.1:47821/mcp --header "Authorization: Bearer <token>"
claude mcp list
```

**Codex**, in `~/.codex/config.toml`:

```toml
[mcp_servers.scrcpy_gui]
url = "http://127.0.0.1:47821/mcp"
http_headers = { "Authorization" = "Bearer <token>" }
```

Check with `codex mcp list`.

**VS Code**, in your user-level MCP configuration:

```json
{
  "servers": {
    "scrcpy-gui": {
      "type": "http",
      "url": "http://127.0.0.1:47821/mcp",
      "headers": {
        "Authorization": "Bearer <token>"
      }
    }
  }
}
```

**Generic**, for clients that only start a local command, using `mcp-remote`:

```json
{
  "mcpServers": {
    "scrcpy-gui": {
      "command": "npx",
      "args": [
        "-y",
        "mcp-remote",
        "http://127.0.0.1:47821/mcp",
        "--header",
        "Authorization:${AUTH_HEADER}"
      ],
      "env": {
        "AUTH_HEADER": "Bearer <token>"
      }
    }
  }
}
```

`${AUTH_HEADER}` is meant literally: `mcp-remote` expands it.

If you regenerate the token or change the port, update every client.

## Security

- The server listens on `127.0.0.1` only.
- Every request needs `Authorization: Bearer <token>`. Without it the reply is HTTP 401.
- The `Host` header must be `127.0.0.1`, `localhost` or `[::1]` with the server's port, and an `Origin` header, if sent, must name one of those hosts. Otherwise the reply is HTTP 403.
- No tool can change the switches, the port or the token.
- The configuration, including the token in plain text, is stored in `mcp.json` in the app's local data folder (on Windows `%LOCALAPPDATA%\com.kb.scrcpy-gui-v3\mcp.json`).

### Allow destructive operations

Off, these are refused:

- `adb_kill_server`, `adb_shell`, `run_console_command`
- `emulator_delete`, `emulator_wipe`
- `emulator_snapshot_restore`, `emulator_snapshot_delete`
- `emulator_backup_restore`, `emulator_backup_delete`
- `emulator_image_uninstall`
- `set_settings` or `start_session` when they include `scrcpy_path`, because it selects the programs ScrcpyGUI runs
- `emulator_edit` when it changes the system image or storage size, which erases the device's data

### Allow physical devices

A serial of the form `emulator-<port>` is an emulator and never needs this switch. Off, these work on emulators only, whether the serial is passed as `device` or is the app's active device:

- `select_device`, `adb_shell`, `run_console_command`
- `start_session`, `stop_session`, `recenter_window`, `list_scrcpy_options`
- `screenshot`, `press_key`, `input_text`, `tap`, `swipe`
- `push_file`, `install_apk`

`adb_connect` and `adb_pair` take a network address, which always counts as a physical device, so they need the switch. `run_console_command` also refuses a command that selects or connects a device itself (such as `-s`, `--serial` or `connect`).

`list_devices` is not gated: it lists physical devices too.

## Tools

51 tools. **D** = needs **Allow destructive operations**. **P** = device tool: a physical device needs **Allow physical devices**.

| Tool | Does | D | P |
| --- | --- | --- | --- |
| **Status and diagnostics** | | | |
| `app_status` | Version, scrcpy, MCP status, SDK problems, sessions | | |
| `get_logs` | Recent System Console lines | | |
| `clear_logs` | Clear the System Console | | |
| `save_report` | Save the console to a new file in Downloads | | |
| `check_scrcpy_update` | Compare scrcpy with the latest release | | |
| `download_scrcpy` | Download and install the latest scrcpy | | |
| **Devices** | | | |
| `list_devices` | Devices, wireless services, active device | | |
| `select_device` | Set the active device | | P |
| `adb_connect` | Connect over the network | | P |
| `adb_pair` | Pair for wireless debugging | | P |
| `adb_kill_server` | Stop adb; all connections drop | D | |
| `adb_shell` | Run a shell command on a device | D | P |
| `run_console_command` | Run an adb or scrcpy command line | D | P |
| **Mirroring and recording** | | | |
| `start_session` | Start mirror, camera or desktop mode | | P |
| `stop_session` | Stop a session and its recording | | P |
| `list_sessions` | Devices with a running session | | |
| `recenter_window` | Centre the mirror window | | P |
| `list_scrcpy_options` | Encoders, displays, cameras, camera sizes, apps | | P |
| `get_render_drivers` | Render drivers scrcpy supports | | |
| **Device controls** | | | |
| `screenshot` | PNG of the screen, optionally saved | | P |
| `press_key` | Press a hardware or navigation key | | P |
| `input_text` | Type text | | P |
| `tap` | Tap a position | | P |
| `swipe` | Swipe between two positions | | P |
| **Files** | | | |
| `push_file` | Copy a file to the device's Download folder | | P |
| `install_apk` | Install an APK | | P |
| **Emulators** | | | |
| `emulator_overview` | Emulators, state, images, SDK problems | | |
| `emulator_snapshots` | Snapshots of an emulator | | |
| `emulator_backups` | Backups | | |
| `emulator_images` | Installed and available system images | | |
| `emulator_start` | Start and wait for boot | | |
| `emulator_stop` | Stop | | |
| `emulator_restart` | Stop and start again | | |
| `emulator_optimize` | Low-resource tweaks on or off | | |
| `emulator_create` | Create an emulator | | |
| `emulator_rename` | Rename | | |
| `emulator_clone` | Copy under a new name | | |
| `emulator_edit` | Change hardware settings or image (see above) | | |
| `emulator_snapshot_save` | Save a snapshot | | |
| `emulator_image_install` | Install a system image, accepting its licence | | |
| `emulator_delete` | Delete (a backup is kept) | D | |
| `emulator_wipe` | Erase data (a backup is kept) | D | |
| `emulator_snapshot_restore` | Restore a snapshot | D | |
| `emulator_snapshot_delete` | Delete a snapshot | D | |
| `emulator_backup_restore` | Restore a backup | D | |
| `emulator_backup_delete` | Delete a backup for good | D | |
| `emulator_image_uninstall` | Uninstall a system image | D | |
| `emulator_open_screen` | Mirror a running emulator | | |
| **Settings and appearance** | | | |
| `get_settings` | Read every setting | | |
| `set_settings` | Change settings | | |
| `get_mcp_status` | Server state, without the token | | |

## Settings

`get_settings` returns every setting and `set_settings` takes the same names, inside `settings`; send only the ones to change. The window updates at once and the reply holds all settings. `start_session` accepts the same names in `overrides`.

| Name | Values | Default |
| --- | --- | --- |
| `session_mode` | `mirror`, `camera`, `desktop` | `mirror` |
| `resolution` | `0`, `3840`, `2560`, `1920`, `1600`, `1280`, `1024`, `800` (strings) | `0` |
| `codec` | `h264`, `h265`, `av1`, `vp8`, `vp9` | `h264` |
| `fps` | `0` (automatic), `30`, `60`, `90`, `120` | `0` |
| `rotation` | `0`, `90`, `180`, `270` (strings) | `0` |
| `render_driver` | 1 to 32 characters; see `get_render_drivers` | `auto` |
| `vsync` | boolean | `true` |
| `ignore_encoder_constraints` | boolean | `false` |
| `bitrate` | 1 to 50 | `8` |
| `hid_keyboard` | boolean | `false` |
| `hid_mouse` | boolean | `false` |
| `pure_hid` | boolean | `false` |
| `stay_awake` | boolean | `false` |
| `keep_active` | boolean | `false` |
| `screen_off` | boolean | `false` |
| `forward_audio` | boolean | `true` |
| `audio_codec` | `auto`, `opus`, `aac`, `flac`, `raw` | `auto` |
| `always_on_top` | boolean | `false` |
| `fullscreen` | boolean | `false` |
| `borderless` | boolean | `false` |
| `remember_window_position` | boolean | `true` |
| `record` | boolean | `false` |
| `record_path` | absolute path, or empty | empty |
| `vd_width` | 480 to 3840 | `1920` |
| `vd_height` | 360 to 2160 | `1080` |
| `vd_dpi` | 120 to 640 | `420` |
| `aspect_ratio_lock` | boolean | `true` |
| `flex_display` | boolean | `false` |
| `background_color` | `#RRGGBB`, or empty | empty |
| `camera_id` | up to 32 characters | empty |
| `camera_aspect` | `0`, `16:9`, `4:3` | `0` |
| `camera_torch` | boolean | `false` |
| `camera_zoom` | 1.0 to 5.0 | `1.0` |
| `scrcpy_path` | existing absolute folder, or empty | empty |
| `theme` | `ultraviolet`, `astro`, `carbon`, `emerald`, `bloodmoon` | `ultraviolet` |
| `color_mode` | `light`, `dark`, `system` | `system` |
| `language` | `en`, `ar`, `es`, `fr`, `id`, `pt-BR`, `ru`, `zh-CN`, `zh-TW` | `en` |
| `shortcut_modifier` | `Alt`, `Ctrl`, `Ctrl+Alt` | `Alt` |

## Results and errors

A successful call returns the data as `structuredContent`, and the same JSON as text in `content`. `screenshot` puts the PNG image first in `content`.

A failed tool call has `isError: true`, the message in `content`, and `structuredContent.error` with `code` and `message`:

| `code` | Meaning |
| --- | --- |
| `invalid_arguments` | Missing, unknown or out of range argument. |
| `authorization_required` | One of the two switches is off. |
| `not_found` | No device selected, or no such session or emulator. |
| `refused` | Refused for safety, such as writing over an existing file. |
| `needs_confirmation` | Would erase data and destructive operations are off. |
| `unhealthy` | The emulator is not running or not healthy. |
| `timeout` | The command took too long. |
| `gui_unavailable` | The app window did not answer. |
| `failed` | The operation failed. |

An unknown tool name or method is a JSON-RPC error instead, not a tool result.

## Limits

- `press_key` accepts `home`, `back`, `app_switch`, `power`, `volume_up`, `volume_down`, `menu`, `enter`, `delete`, `tab`, `escape`, `notifications`, `wake`, `sleep`. There is no rotate key.
- `input_text` types printable ASCII only, up to 500 characters.
- There is no separate recording tool: pass `record` (and `record_path`, a folder) to `start_session`.
- Timeouts: 120 seconds for `adb_shell`, `run_console_command` and `list_scrcpy_options`; 30 seconds for the adb calls behind `list_devices`, `adb_pair`, `screenshot`, `press_key`, `input_text`, `tap` and `swipe`; 5 seconds for `adb_connect`.
- The app window answers settings, session and log requests. It has 15 seconds, or 60 for starting a session.
- `screenshot` with `save_path` needs an absolute `.png` path in an existing folder and never writes over a file. `save_report` never writes over one either.
- Only `POST` is served (no event stream), and a request body may be at most 1 MiB.

## Example

```bash
curl -s http://127.0.0.1:47821/mcp \
  -H "Authorization: Bearer <token>" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'

curl -s http://127.0.0.1:47821/mcp \
  -H "Authorization: Bearer <token>" \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_settings","arguments":{}}}'
```
