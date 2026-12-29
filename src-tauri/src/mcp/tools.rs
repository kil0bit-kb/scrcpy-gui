//! Runs a tool, reusing the GUI's own commands and the `emulator` module.

use std::io::{ErrorKind, Write};
use std::path::Path;
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use super::protocol::{self, ToolError, KEYS};
use super::{permissions, public_status, ui_request};
use crate::emulator::{self, avd, backup, images, lifecycle, runtime, sdk::Env, snapshot, AvdState, Config, Log};
use crate::{commands, ScrcpyState};

/// Shell and console commands, then the short device calls.
const COMMAND_TIMEOUT: u64 = 120;
const ADB_TIMEOUT: u64 = 30;

type Result<T> = std::result::Result<T, ToolError>;

pub async fn call(app: &AppHandle, name: &str, args: Value) -> Value {
    match run(app, name, &args).await {
        Ok(result) => result,
        Err(e) => protocol::failure(&e),
    }
}

async fn limited<T>(seconds: u64, work: impl std::future::Future<Output = T>) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(seconds), work)
        .await
        .map_err(|_| ToolError::new("timeout", format!("Timed out after {seconds} seconds")))
}

/// A string argument that validation has already required.
fn text<'a>(args: &'a Value, key: &str) -> &'a str {
    args[key].as_str().unwrap_or_default()
}

fn owned(args: &Value, key: &str) -> String {
    text(args, key).to_string()
}

fn avd_name(args: &Value, key: &str) -> Result<String> {
    let name = owned(args, key);
    avd::validate_name(&name)?;
    Ok(name)
}

fn avd_config(value: &Value) -> Config {
    let number = |key: &str| value[key].as_u64();
    Config {
        ram_mb: number("ram_mb"),
        cores: number("cores"),
        width: number("width"),
        height: number("height"),
        density: number("density"),
        storage_mb: number("storage_mb"),
        gpu: value["gpu"].as_str().map(String::from),
    }
}

/// The GUI's custom scrcpy folder.
fn scrcpy_path(state: &Value) -> Option<String> {
    state["settings"]["scrcpyPath"].as_str().filter(|p| !p.is_empty()).map(String::from)
}

async fn custom_path(app: &AppHandle) -> Option<String> {
    ui_request(app, "get_state", json!({})).await.ok().and_then(|s| scrcpy_path(&s))
}

/// The serial to act on (gated) and the GUI's scrcpy folder.
async fn target(app: &AppHandle, args: &Value) -> Result<(String, Option<String>)> {
    let argument = args["device"].as_str();
    let state = match ui_request(app, "get_state", json!({})).await {
        Ok(state) => state,
        Err(_) if argument.is_some() => Value::Null,
        Err(e) => return Err(e),
    };
    let serial = protocol::resolve_device(argument, state["activeDevice"].as_str(), permissions(app))?;
    Ok((serial, scrcpy_path(&state)))
}

/// Turns the `{success, message}` replies of the GUI commands into a result.
fn checked(reply: Value) -> Result<Value> {
    if reply["success"] == false || reply["error"] == true {
        let message = ["message", "stderr", "output", "stdout"]
            .iter()
            .find_map(|k| reply[*k].as_str().filter(|s| !s.trim().is_empty()))
            .map(str::to_string)
            .unwrap_or_else(|| match reply["code"].as_i64() {
                Some(code) => format!("The command failed with exit code {code}"),
                None => "The command failed".into(),
            });
        return Err(ToolError::failed(message.trim()));
    }
    Ok(reply)
}

/// Runs emulator work off the async threads; unit results become `{ok: true}`.
async fn emu<T: Serialize + Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(&Env, Log) -> emulator::Result<T> + Send + 'static,
) -> Result<Value> {
    let done = crate::emulator_commands::blocking_raw(app.clone(), work).await.map_err(ToolError::failed)??;
    match serde_json::to_value(done).map_err(|e| ToolError::failed(e.to_string()))? {
        Value::Null => Ok(json!({ "ok": true })),
        value => Ok(value),
    }
}

async fn adb(serial: &str, custom: Option<String>, args: &[&str]) -> Result<Vec<u8>> {
    let mut command = commands::create_command(commands::get_binary_path("adb", custom));
    command.arg("-s").arg(serial).args(args).kill_on_drop(true);
    let output = limited(ADB_TIMEOUT, command.output()).await?.map_err(|e| ToolError::failed(e.to_string()))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        Err(ToolError::failed(format!("adb failed: {}", error.trim())))
    }
}

/// Where the PNG starts (some devices print warnings first), its width and height.
fn png_info(bytes: &[u8]) -> Option<(usize, u32, u32)> {
    let start = bytes.windows(8).position(|w| w == b"\x89PNG\r\n\x1a\n")?;
    let header = bytes.get(start + 16..start + 24)?;
    let number = |at: usize| u32::from_be_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    Some((start, number(0), number(4)))
}

/// A screenshot only ever writes a new .png file.
fn check_save_path(path: &Path) -> Result<()> {
    let png = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if !png || !path.parent().is_some_and(Path::is_dir) {
        return Err(ToolError::invalid("'save_path' must end in .png and its folder must exist"));
    }
    if path.symlink_metadata().is_ok() {
        return Err(already_exists(path));
    }
    Ok(())
}

fn already_exists(path: &Path) -> ToolError {
    ToolError::new("refused", format!("'{}' already exists", path.display()))
}

async fn screenshot(app: &AppHandle, args: &Value) -> Result<Value> {
    let save = args["save_path"].as_str().map(Path::new);
    if let Some(path) = save {
        check_save_path(path)?;
    }
    let (serial, custom) = target(app, args).await?;
    let out = adb(&serial, custom, &["exec-out", "screencap", "-p"]).await?;
    let (start, width, height) = png_info(&out).ok_or_else(|| ToolError::failed("The device returned no PNG image"))?;
    let png = &out[start..];
    let mut info = json!({ "device": serial, "width": width, "height": height, "bytes": png.len() });
    if let Some(path) = save {
        std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(path)
            .and_then(|mut file| file.write_all(png))
            .map_err(|e| match e.kind() {
                ErrorKind::AlreadyExists => already_exists(path),
                _ => ToolError::failed(format!("Failed to write the image: {e}")),
            })?;
        info["path"] = json!(path);
    }
    Ok(protocol::image(base64::engine::general_purpose::STANDARD.encode(png), info))
}

/// An existing absolute file, as a process argument.
fn file_argument(args: &Value, extension: Option<&str>) -> Result<String> {
    let path = Path::new(text(args, "path"));
    let right_type = extension.is_none_or(|x| path.extension().is_some_and(|e| e.eq_ignore_ascii_case(x)));
    if !path.is_file() || !right_type {
        let wanted = extension.map(|x| format!(" ending in .{x}")).unwrap_or_default();
        return Err(ToolError::invalid(format!("'path' must be an existing file{wanted}")));
    }
    Ok(owned(args, "path"))
}

fn sessions(app: &AppHandle) -> Vec<String> {
    let mut devices: Vec<String> = app.state::<ScrcpyState>().processes.lock().unwrap().keys().cloned().collect();
    devices.sort();
    devices
}

async fn logs(app: &AppHandle, limit: usize) -> Result<Vec<Value>> {
    let state = ui_request(app, "get_state", json!({})).await?;
    let lines = state["logs"].as_array().cloned().unwrap_or_default();
    Ok(lines[lines.len().saturating_sub(limit)..].to_vec())
}

async fn start_session(app: &AppHandle, device: String, overrides: Map<String, Value>) -> Result<Value> {
    ui_request(app, "start_session", json!({ "device": device, "overrides": overrides })).await
}

async fn run(app: &AppHandle, name: &str, args: &Value) -> Result<Value> {
    let tool = protocol::find(name).ok_or_else(|| ToolError::new("not_found", "Unknown tool"))?;
    let perms = permissions(app);
    protocol::check_call(tool, args, perms)?;
    // Passed to the emulator functions as `confirmed`; destructive tools are gated above.
    let confirmed = perms.destructive;

    if name == "screenshot" {
        return screenshot(app, args).await;
    }
    let value = match name {
        "app_status" => {
            let scrcpy = commands::check_scrcpy(custom_path(app).await).await;
            let sdk = emu(app, |env, _| {
                Ok(json!({ "path": env.sdk.as_ref().map(|p| p.display().to_string()), "problems": env.problems() }))
            })
            .await?;
            json!({
                "version": app.package_info().version.to_string(),
                "scrcpy": scrcpy,
                "mcp": public_status(app),
                "androidSdk": sdk,
                "sessions": sessions(app),
            })
        }
        "get_logs" => json!({ "logs": logs(app, args["limit"].as_u64().unwrap_or(100) as usize).await? }),
        "clear_logs" => ui_request(app, "clear_logs", json!({})).await?,
        "save_report" => {
            let file = match args["name"].as_str() {
                Some(name) => name.to_string(),
                None => format!("scrcpy-gui-report-{}.txt", chrono::Local::now().format("%Y%m%d-%H%M%S")),
            };
            let safe = file.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && file.bytes().any(|b| b != b'.');
            if !safe {
                return Err(ToolError::invalid("'name' may only use letters, digits, '.', '_' and '-'"));
            }
            let downloads = app.path().download_dir().map_err(|e| ToolError::failed(e.to_string()))?;
            if downloads.join(&file).exists() {
                return Err(ToolError::new("refused", format!("'{file}' already exists in Downloads")));
            }
            let content: Vec<String> =
                logs(app, usize::MAX).await?.iter().filter_map(|l| l.as_str().map(String::from)).collect();
            let path = commands::save_report(app.clone(), content.join("\n"), file).await.map_err(ToolError::failed)?;
            json!({ "path": path })
        }
        "check_scrcpy_update" => commands::check_scrcpy_update(custom_path(app).await).await,
        "download_scrcpy" => {
            commands::download_scrcpy(app.clone()).await.map_err(ToolError::failed)?;
            json!({ "ok": true })
        }
        "list_devices" => {
            let state = ui_request(app, "get_state", json!({})).await.unwrap_or(Value::Null);
            let custom = scrcpy_path(&state);
            let found = checked(limited(ADB_TIMEOUT, commands::get_devices(custom.clone())).await?)?;
            let mdns = limited(ADB_TIMEOUT, commands::get_mdns_devices(custom)).await?;
            let devices: Vec<Value> = found["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|serial| {
                    json!({
                        "serial": serial,
                        "model": found["deviceModels"][serial],
                        "avdName": found["emulatorNames"][serial],
                        "isEmulator": commands::is_emulator_serial(serial),
                    })
                })
                .collect();
            json!({
                "devices": devices,
                "mdnsServices": mdns["services"].as_array().cloned().unwrap_or_default(),
                "activeDevice": state["activeDevice"],
            })
        }
        "select_device" => ui_request(app, "select_device", json!({ "device": text(args, "device") })).await?,
        "adb_connect" => {
            let custom = custom_path(app).await;
            let reply = commands::adb_connect(app.clone(), owned(args, "address"), custom, None).await;
            checked(reply.map_err(ToolError::failed)?)?
        }
        "adb_pair" => {
            let custom = custom_path(app).await;
            let pair = commands::adb_pair(app.clone(), owned(args, "address"), owned(args, "code"), custom);
            checked(limited(ADB_TIMEOUT, pair).await?.map_err(ToolError::failed)?)?
        }
        "adb_kill_server" => {
            let custom = custom_path(app).await;
            checked(commands::kill_adb(app.clone(), custom).await.map_err(ToolError::failed)?)?
        }
        "adb_shell" => {
            let (serial, custom) = target(app, args).await?;
            let shell = commands::adb_shell(serial, owned(args, "command"), custom);
            checked(limited(COMMAND_TIMEOUT, shell).await?)?
        }
        "run_console_command" => {
            // With physical access a command such as `devices` needs no device at all.
            let (device, custom) = match target(app, args).await {
                Ok((serial, custom)) => (Some(serial), custom),
                Err(e) if perms.physical && e.code != "invalid_arguments" => (None, custom_path(app).await),
                Err(e) => return Err(e),
            };
            let run = commands::run_terminal_command(device, owned(args, "command"), custom);
            checked(limited(COMMAND_TIMEOUT, run).await?)?
        }
        "start_session" => {
            let (serial, _) = target(app, args).await?;
            let mut settings = args["overrides"].as_object().cloned().unwrap_or_default();
            for (argument, setting) in [("record", "record"), ("record_path", "record_path"), ("mode", "session_mode")] {
                if let Some(value) = args.get(argument) {
                    settings.insert(setting.to_string(), value.clone());
                }
            }
            start_session(app, serial, protocol::gui_settings(&settings)).await?
        }
        "stop_session" => {
            let (serial, _) = target(app, args).await?;
            ui_request(app, "stop_session", json!({ "device": serial })).await?
        }
        "list_sessions" => json!({ "sessions": sessions(app) }),
        "recenter_window" => {
            let (serial, _) = target(app, args).await?;
            if !sessions(app).contains(&serial) {
                return Err(ToolError::new("not_found", format!("No session is running on {serial}")));
            }
            commands::recenter_device(&app.state::<ScrcpyState>(), &serial);
            json!({ "device": serial })
        }
        "list_scrcpy_options" => {
            let (serial, custom) = target(app, args).await?;
            let flag = format!("--list-{}", text(args, "kind").replace('_', "-"));
            checked(limited(COMMAND_TIMEOUT, commands::list_scrcpy_options(serial, flag, custom)).await?)?
        }
        "get_render_drivers" => checked(commands::get_render_drivers(custom_path(app).await).await)?,
        "press_key" => {
            let (serial, custom) = target(app, args).await?;
            let keys = KEYS.iter().find(|k| k.0 == text(args, "key")).map(|k| k.1).unwrap_or_default();
            adb(&serial, custom, &[&["shell"], keys].concat()).await?;
            json!({ "device": serial })
        }
        "input_text" => {
            let chunks = protocol::input_text_args(text(args, "text"))?;
            let (serial, custom) = target(app, args).await?;
            for chunk in &chunks {
                adb(&serial, custom.clone(), &["shell", "input", "text", chunk]).await?;
            }
            json!({ "device": serial })
        }
        "tap" | "swipe" => {
            let (serial, custom) = target(app, args).await?;
            let keys: &[&str] = if name == "tap" { &["x", "y"] } else { &["x1", "y1", "x2", "y2", "duration_ms"] };
            let numbers: Vec<String> = keys.iter().filter_map(|k| args[*k].as_u64()).map(|n| n.to_string()).collect();
            let mut command = vec!["shell", "input", name];
            command.extend(numbers.iter().map(String::as_str));
            adb(&serial, custom, &command).await?;
            json!({ "device": serial })
        }
        "push_file" => {
            let path = file_argument(args, None)?;
            let (serial, custom) = target(app, args).await?;
            checked(commands::push_file(serial, path, custom).await)?
        }
        "install_apk" => {
            let path = file_argument(args, Some("apk"))?;
            let (serial, custom) = target(app, args).await?;
            checked(commands::install_apk(serial, path, custom).await)?
        }
        "emulator_overview" => emu(app, |env, _| Ok(emulator::overview(env))).await?,
        "emulator_snapshots" => {
            let avd = avd_name(args, "name")?;
            json!({ "snapshots": emu(app, move |env, _| snapshot::list(env, &avd)).await? })
        }
        "emulator_backups" => json!({ "backups": emu(app, |env, _| Ok(backup::list(env, None))).await? }),
        "emulator_images" => json!({ "images": emu(app, |env, _| images::available(env)).await? }),
        "emulator_start" | "emulator_restart" => {
            let avd = avd_name(args, "name")?;
            let options = runtime::StartOptions { cold: args["cold"] == true, ..Default::default() };
            if name == "emulator_start" {
                emu(app, move |env, log| runtime::start(env, &avd, &options, log)).await?
            } else {
                emu(app, move |env, log| runtime::restart(env, &avd, &options, log)).await?
            }
        }
        "emulator_stop" => {
            let avd = avd_name(args, "name")?;
            emu(app, move |env, log| runtime::stop(env, &avd, true, log)).await?
        }
        "emulator_optimize" => {
            let (avd, on) = (avd_name(args, "name")?, args["on"] == true);
            emu(app, move |env, log| runtime::optimize(env, &avd, on, &[], &[], log)).await?
        }
        "emulator_create" => {
            let (avd, image) = (avd_name(args, "name")?, owned(args, "image"));
            let config = avd_config(&args["config"]);
            emu(app, move |env, log| lifecycle::create(env, &avd, &image, &config, log).map(|_| ())).await?
        }
        "emulator_rename" | "emulator_clone" => {
            let (avd, new) = (avd_name(args, "name")?, avd_name(args, "new_name")?);
            if name == "emulator_rename" {
                emu(app, move |env, log| lifecycle::rename(env, &avd, &new, log).map(|_| ())).await?
            } else {
                emu(app, move |env, log| lifecycle::clone(env, &avd, &new, log).map(|_| ())).await?
            }
        }
        "emulator_edit" => {
            let avd = avd_name(args, "name")?;
            let config = avd_config(&args["config"]);
            let image = args["image"].as_str().map(String::from);
            emu(app, move |env, log| lifecycle::edit(env, &avd, &config, image.as_deref(), confirmed, log)).await?
        }
        "emulator_snapshot_save" | "emulator_snapshot_restore" | "emulator_snapshot_delete" => {
            let (avd, snap) = (avd_name(args, "name")?, owned(args, "snapshot"));
            match name {
                "emulator_snapshot_save" => emu(app, move |env, log| snapshot::save(env, &avd, &snap, log)).await?,
                "emulator_snapshot_restore" => {
                    emu(app, move |env, log| snapshot::restore(env, &avd, &snap, confirmed, log)).await?
                }
                _ => emu(app, move |env, log| snapshot::delete(env, &avd, &snap, confirmed, log)).await?,
            }
        }
        "emulator_delete" => {
            let avd = avd_name(args, "name")?;
            emu(app, move |env, log| lifecycle::delete(env, &avd, confirmed, log).map(|_| ())).await?
        }
        "emulator_wipe" => {
            let avd = avd_name(args, "name")?;
            emu(app, move |env, log| lifecycle::wipe(env, &avd, confirmed, log).map(|_| ())).await?
        }
        "emulator_backup_restore" => {
            let id = owned(args, "id");
            emu(app, move |env, log| backup::restore(env, &id, confirmed, log)).await?
        }
        "emulator_backup_delete" => {
            let id = owned(args, "id");
            emu(app, move |env, log| backup::delete(env, &id, confirmed, log)).await?
        }
        "emulator_image_install" => {
            let package = owned(args, "package");
            // The call itself is the confirmation, as in the GUI.
            emu(app, move |env, log| images::install(env, &package, true, log)).await?
        }
        "emulator_image_uninstall" => {
            let package = owned(args, "package");
            emu(app, move |env, log| images::uninstall(env, &package, confirmed, log)).await?
        }
        "emulator_open_screen" => {
            let avd = avd_name(args, "name")?;
            let serial = crate::emulator_commands::blocking_raw(app.clone(), move |env, _| {
                let overview = emulator::overview(env);
                let found = overview.avds.into_iter().find(|a| a.name == avd);
                Ok(found.map(|a| (a.state == AvdState::Running).then_some(a.serial).flatten()))
            })
            .await
            .map_err(ToolError::failed)??
            .ok_or_else(|| ToolError::new("not_found", "No emulator of that name"))?
            .ok_or_else(|| ToolError::new("refused", "The emulator is not running: start it first"))?;
            start_session(app, serial, Map::new()).await?
        }
        "get_settings" => protocol::tool_settings(&ui_request(app, "get_state", json!({})).await?["settings"]),
        "set_settings" => {
            let settings = protocol::gui_settings(args["settings"].as_object().unwrap_or(&Map::new()));
            protocol::tool_settings(&ui_request(app, "set_settings", json!({ "settings": settings })).await?)
        }
        "get_mcp_status" => public_status(app),
        _ => return Err(ToolError::new("not_found", "Unknown tool")),
    };
    Ok(protocol::success(if value.is_object() { value } else { json!({ "result": value }) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_size_is_read_past_a_warning() {
        let mut bytes = b"[Warning] two displays\n\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend([0, 0, 4, 56, 0, 0, 9, 96]);
        assert_eq!(png_info(&bytes), Some((23, 1080, 2400)));
        assert_eq!(png_info(b"error"), None);
    }

    #[test]
    fn screenshots_never_overwrite() {
        let dir = crate::emulator::testutil::temp_dir("mcp-shot");
        let path = dir.join("a.png");
        assert!(check_save_path(&path).is_ok());
        std::fs::write(&path, "old").unwrap();
        let e = check_save_path(&path).unwrap_err();
        assert_eq!((e.code, e.message), ("refused", format!("'{}' already exists", path.display())));
        assert_eq!(check_save_path(&dir.join("a.txt")).unwrap_err().code, "invalid_arguments");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn command_failures_become_errors() {
        let failed = json!({ "success": false, "stderr": "no device\n" });
        assert_eq!(checked(failed).unwrap_err().message, "no device");
        assert!(checked(json!({ "error": true, "message": "ADB returned error" })).is_err());
        assert!(checked(json!({ "success": true })).is_ok());
        let shell = json!({ "success": false, "output": "", "stderr": "ls: /nope: No such file\n", "code": 1 });
        assert_eq!(checked(shell).unwrap_err().message, "ls: /nope: No such file");
        let silent = json!({ "success": false, "output": "", "stderr": "", "code": 1 });
        assert_eq!(checked(silent).unwrap_err().message, "The command failed with exit code 1");
    }
}
