//! JSON-RPC, the tool registry, argument validation and authorization. No Tauri types.

use std::path::Path;
use std::sync::OnceLock;

use serde_json::{json, Map, Value};

use crate::commands::{is_emulator_serial, split_args};

const VERSIONS: [&str; 5] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"];
const DEFAULT_VERSION: &str = "2025-11-25";
const INSTRUCTIONS: &str = "Controls the running ScrcpyGUI desktop app: Android devices, scrcpy mirroring and \
recording, emulators and settings. Destructive tools and physical devices must be allowed by the user in the \
MCP Server panel.";

// ---- errors and results ----

#[derive(Debug, Clone, PartialEq)]
pub struct ToolError {
    pub code: &'static str,
    pub message: String,
}

impl ToolError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_arguments", message)
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new("failed", message)
    }
}

impl From<crate::emulator::Error> for ToolError {
    fn from(e: crate::emulator::Error) -> Self {
        use crate::emulator::ErrorKind;
        let code = match e.kind {
            ErrorKind::Failed => "failed",
            ErrorKind::Usage => "invalid_arguments",
            ErrorKind::Unhealthy => "unhealthy",
            ErrorKind::Refused => "refused",
            ErrorKind::NeedsConfirmation => "needs_confirmation",
        };
        Self::new(code, e.message)
    }
}

/// `value` must be a JSON object.
pub fn success(value: Value) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_default();
    json!({ "content": [{ "type": "text", "text": text }], "structuredContent": value })
}

pub fn image(png_base64: String, info: Value) -> Value {
    let mut result = success(info);
    if let Some(content) = result["content"].as_array_mut() {
        content.insert(0, json!({ "type": "image", "data": png_base64, "mimeType": "image/png" }));
    }
    result
}

pub fn failure(e: &ToolError) -> Value {
    json!({
        "isError": true,
        "content": [{ "type": "text", "text": e.message }],
        "structuredContent": { "error": { "code": e.code, "message": e.message } },
    })
}

// ---- settings ----

#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Choice(&'static [&'static str]),
    IntChoice(&'static [i64]),
    Int(i64, i64),
    Number(f64, f64),
    Text(usize, usize),
    Format(&'static str),
}

/// What the GUI shows for a setting it has never stored.
#[derive(Clone, Copy)]
enum Unset {
    Bool(bool),
    Int(i64),
    Number(f64),
    Text(&'static str),
}

impl Unset {
    fn value(self) -> Value {
        match self {
            Self::Bool(v) => json!(v),
            Self::Int(v) => json!(v),
            Self::Number(v) => json!(v),
            Self::Text(v) => json!(v),
        }
    }
}

/// The one list of settings: (tool name, GUI key, type and range, default).
const SETTINGS: &[(&str, &str, Kind, Unset)] = &[
    ("session_mode", "sessionMode", Kind::Choice(&["mirror", "camera", "desktop"]), Unset::Text("mirror")),
    ("resolution", "res", Kind::Choice(&["0", "3840", "2560", "1920", "1600", "1280", "1024", "800"]), Unset::Text("0")),
    ("codec", "codec", Kind::Choice(&["h264", "h265", "av1", "vp8", "vp9"]), Unset::Text("h264")),
    ("fps", "fps", Kind::IntChoice(&[0, 30, 60, 90, 120]), Unset::Int(0)),
    ("rotation", "rotation", Kind::Choice(&["0", "90", "180", "270"]), Unset::Text("0")),
    ("render_driver", "renderDriver", Kind::Text(1, 32), Unset::Text("auto")),
    ("vsync", "vsync", Kind::Bool, Unset::Bool(true)),
    ("ignore_encoder_constraints", "ignoreVideoEncoderConstraints", Kind::Bool, Unset::Bool(false)),
    ("bitrate", "bitrate", Kind::Int(1, 50), Unset::Int(8)),
    ("hid_keyboard", "hidKeyboard", Kind::Bool, Unset::Bool(false)),
    ("hid_mouse", "hidMouse", Kind::Bool, Unset::Bool(false)),
    ("pure_hid", "otgPure", Kind::Bool, Unset::Bool(false)),
    ("stay_awake", "stayAwake", Kind::Bool, Unset::Bool(false)),
    ("keep_active", "keepActive", Kind::Bool, Unset::Bool(false)),
    ("screen_off", "turnOff", Kind::Bool, Unset::Bool(false)),
    ("forward_audio", "audioEnabled", Kind::Bool, Unset::Bool(true)),
    ("audio_codec", "audioCodec", Kind::Choice(&["auto", "opus", "aac", "flac", "raw"]), Unset::Text("auto")),
    ("always_on_top", "alwaysOnTop", Kind::Bool, Unset::Bool(false)),
    ("fullscreen", "fullscreen", Kind::Bool, Unset::Bool(false)),
    ("borderless", "borderless", Kind::Bool, Unset::Bool(false)),
    ("remember_window_position", "rememberWindowPosition", Kind::Bool, Unset::Bool(true)),
    ("record", "record", Kind::Bool, Unset::Bool(false)),
    ("record_path", "recordPath", Kind::Format("absolute-path-or-empty"), Unset::Text("")),
    ("vd_width", "vdWidth", Kind::Int(480, 3840), Unset::Int(1920)),
    ("vd_height", "vdHeight", Kind::Int(360, 2160), Unset::Int(1080)),
    ("vd_dpi", "vdDpi", Kind::Int(120, 640), Unset::Int(420)),
    ("aspect_ratio_lock", "aspectRatioLock", Kind::Bool, Unset::Bool(true)),
    ("flex_display", "flexDisplay", Kind::Bool, Unset::Bool(false)),
    ("background_color", "backgroundColor", Kind::Format("color"), Unset::Text("")),
    ("camera_id", "cameraId", Kind::Text(0, 32), Unset::Text("")),
    ("camera_aspect", "cameraAr", Kind::Choice(&["0", "16:9", "4:3"]), Unset::Text("0")),
    ("camera_torch", "cameraTorch", Kind::Bool, Unset::Bool(false)),
    ("camera_zoom", "cameraZoom", Kind::Number(1.0, 5.0), Unset::Number(1.0)),
    ("scrcpy_path", "scrcpyPath", Kind::Format("directory-or-empty"), Unset::Text("")),
    ("theme", "theme", Kind::Choice(&["ultraviolet", "astro", "carbon", "emerald", "bloodmoon"]), Unset::Text("ultraviolet")),
    ("color_mode", "colorMode", Kind::Choice(&["light", "dark", "system"]), Unset::Text("system")),
    ("language", "locale", Kind::Choice(&["en", "ar", "es", "fr", "id", "pt-BR", "ru", "zh-CN", "zh-TW"]), Unset::Text("en")),
    ("shortcut_modifier", "shortcutModifier", Kind::Choice(&["Alt", "Ctrl", "Ctrl+Alt"]), Unset::Text("Alt")),
];

fn settings_schema() -> Value {
    let properties: Map<String, Value> = SETTINGS
        .iter()
        .map(|(name, _, kind, _)| {
            let schema = match *kind {
                Kind::Bool => json!({ "type": "boolean" }),
                Kind::Choice(values) => json!({ "type": "string", "enum": values }),
                Kind::IntChoice(values) => json!({ "type": "integer", "enum": values }),
                Kind::Int(min, max) => json!({ "type": "integer", "minimum": min, "maximum": max }),
                Kind::Number(min, max) => json!({ "type": "number", "minimum": min, "maximum": max }),
                Kind::Text(min, max) => json!({ "type": "string", "minLength": min, "maxLength": max }),
                Kind::Format(format) => json!({ "type": "string", "format": format }),
            };
            (name.to_string(), schema)
        })
        .collect();
    object(Value::Object(properties), &[])
}

/// Validated settings under the GUI's keys. `fps` 0 means automatic, which the GUI stores as null.
pub fn gui_settings(settings: &Map<String, Value>) -> Map<String, Value> {
    SETTINGS
        .iter()
        .filter_map(|(name, key, ..)| {
            let value = settings.get(*name)?;
            let value = if *name == "fps" && value.as_i64() == Some(0) { Value::Null } else { value.clone() };
            Some((key.to_string(), value))
        })
        .collect()
}

/// The GUI's settings under the tool names, the reverse of `gui_settings`: every
/// entry of `SETTINGS`, with its default where the GUI has no value.
pub fn tool_settings(gui: &Value) -> Value {
    let settings: Map<String, Value> = SETTINGS
        .iter()
        .map(|(name, key, _, unset)| {
            let value = gui.get(*key).filter(|v| !v.is_null()).cloned().unwrap_or_else(|| unset.value());
            (name.to_string(), value)
        })
        .collect();
    Value::Object(settings)
}

// ---- tool registry ----

/// What the physical-device gate looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    None,
    /// The `device` argument, or the GUI's active device.
    Device,
    /// A network address: always a physical device.
    Address,
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub schema: Value,
    pub target: Target,
    pub destructive: bool,
    pub read_only: bool,
    pub idempotent: bool,
    pub open_world: bool,
}

impl Tool {
    fn new(name: &'static str, title: &'static str, description: &'static str, schema: Value) -> Self {
        Self {
            name,
            title,
            description,
            schema,
            target: Target::None,
            destructive: false,
            read_only: false,
            idempotent: false,
            open_world: false,
        }
    }
    fn read(mut self) -> Self {
        self.read_only = true;
        self.idempotent = true;
        self
    }
    fn destroys(mut self) -> Self {
        self.destructive = true;
        self
    }
    fn repeatable(mut self) -> Self {
        self.idempotent = true;
        self
    }
    fn online(mut self) -> Self {
        self.open_world = true;
        self
    }
    fn device(mut self) -> Self {
        self.target = Target::Device;
        self
    }
    fn address(mut self) -> Self {
        self.target = Target::Address;
        self
    }

    fn describe(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": self.schema,
            "annotations": {
                "readOnlyHint": self.read_only,
                "destructiveHint": self.destructive,
                "idempotentHint": self.idempotent,
                "openWorldHint": self.open_world,
            },
        })
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}

fn empty() -> Value {
    object(json!({}), &[])
}

fn text(max: usize) -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": max })
}

fn int(min: i64, max: i64) -> Value {
    json!({ "type": "integer", "minimum": min, "maximum": max })
}

fn boolean() -> Value {
    json!({ "type": "boolean" })
}

/// An object schema with an optional `device` added.
fn with_device(mut properties: Value, required: &[&str]) -> Value {
    properties["device"] = json!({ "type": "string", "minLength": 1, "maxLength": 256,
        "description": "Device serial; the GUI's active device when omitted." });
    object(properties, required)
}

/// Mirrors `emulator::Config`.
fn config_schema() -> Value {
    object(
        json!({
            "ram_mb": { "type": "integer", "minimum": 512 },
            "cores": { "type": "integer", "minimum": 1 },
            "width": int(240, 7680),
            "height": int(240, 7680),
            "density": int(80, 960),
            "storage_mb": int(2048, 1 << 20),
            "gpu": text(32),
        }),
        &[],
    )
}

fn registry() -> Vec<Tool> {
    let t = Tool::new;
    let name = || object(json!({ "name": text(100) }), &["name"]);
    let names = || object(json!({ "name": text(100), "new_name": text(100) }), &["name", "new_name"]);
    let start = || object(json!({ "name": text(100), "cold": boolean() }), &["name"]);
    let snapshot = || object(json!({ "name": text(100), "snapshot": text(100) }), &["name", "snapshot"]);
    let id = || object(json!({ "id": text(200) }), &["id"]);
    let package = || object(json!({ "package": text(200) }), &["package"]);
    let point = || int(0, 10000);
    let path = || json!({ "type": "string", "format": "absolute-path" });
    vec![
        // Status and diagnostics
        t("app_status", "App status", "App version, scrcpy availability, MCP server status, Android SDK problems and running sessions.", empty()).read(),
        t("get_logs", "Get logs", "The most recent lines of the app's System Console.", object(json!({ "limit": int(1, 100) }), &[])).read(),
        t("clear_logs", "Clear logs", "Clear the app's System Console.", empty()).repeatable(),
        t("save_report", "Save report", "Save the console lines to a new file in the Downloads folder.", object(json!({ "name": { "type": "string", "minLength": 1, "maxLength": 64, "description": "File name using letters, digits, '.', '_' or '-'." } }), &[])),
        t("check_scrcpy_update", "Check scrcpy update", "Compare the installed scrcpy version with the latest release.", empty()).read().online(),
        t("download_scrcpy", "Download scrcpy", "Download and install the latest scrcpy release.", empty()).online().repeatable(),
        // Devices
        t("list_devices", "List devices", "Connected adb devices, wireless debugging services and the active device.", empty()).read(),
        t("select_device", "Select device", "Make a device the GUI's active device.", object(json!({ "device": text(256) }), &["device"])).device().repeatable(),
        t("adb_connect", "adb connect", "Connect to a device over the network (host or ip, optional :port).", object(json!({ "address": text(255) }), &["address"])).address().online(),
        t("adb_pair", "adb pair", "Pair with a device for wireless debugging using its 6 digit code.", object(json!({ "address": text(255), "code": { "type": "string", "minLength": 6, "maxLength": 6 } }), &["address", "code"])).address().online(),
        t("adb_kill_server", "Kill adb server", "Stop the adb server and every adb process; all adb connections drop.", empty()).destroys(),
        t("adb_shell", "adb shell", "Run a shell command on a device. Times out after 120 seconds.", with_device(json!({ "command": text(4000) }), &["command"])).device().destroys(),
        t("run_console_command", "Run console command", "Run an adb or scrcpy command line, as typed into the System Console. Times out after 120 seconds.", with_device(json!({ "command": text(4000) }), &["command"])).device().destroys(),
        // Mirroring and recording
        t("start_session", "Start session", "Start mirroring, camera or desktop mode on a device. Recording is a session option (scrcpy --record): set record true, record_path is the output folder. Overriding scrcpy_path needs destructive operations allowed.",
            with_device(json!({ "record": boolean(), "record_path": path(), "mode": { "type": "string", "enum": ["mirror", "camera", "desktop"] }, "overrides": settings_schema() }), &[])).device(),
        t("stop_session", "Stop session", "Stop the scrcpy session of a device; this also ends its recording.", with_device(json!({}), &[])).device().repeatable(),
        t("list_sessions", "List sessions", "Devices with a running scrcpy session.", empty()).read(),
        t("recenter_window", "Recenter window", "Move a device's mirror window back to the centre of the screen.", with_device(json!({}), &[])).device().repeatable(),
        t("list_scrcpy_options", "List scrcpy options", "Encoders, displays, cameras, camera sizes or apps that scrcpy reports for a device.",
            with_device(json!({ "kind": { "type": "string", "enum": ["encoders", "displays", "cameras", "camera_sizes", "apps"] } }), &["kind"])).device().read(),
        t("get_render_drivers", "Render drivers", "Render drivers the installed scrcpy supports.", empty()).read(),
        // Device controls
        t("screenshot", "Screenshot", "Capture the device screen as a PNG image; save_path (absolute, .png) also writes it to a new file on this computer.", with_device(json!({ "save_path": path() }), &[])).device().read(),
        t("press_key", "Press key", "Press a hardware or navigation key on a device.",
            with_device(json!({ "key": { "type": "string", "enum": KEYS.iter().map(|k| k.0).collect::<Vec<_>>() } }), &["key"])).device(),
        t("input_text", "Type text", "Type printable ASCII text into the focused field of a device.", with_device(json!({ "text": text(500) }), &["text"])).device(),
        t("tap", "Tap", "Tap the screen at a pixel position.", with_device(json!({ "x": point(), "y": point() }), &["x", "y"])).device(),
        t("swipe", "Swipe", "Swipe from one pixel position to another.",
            with_device(json!({ "x1": point(), "y1": point(), "x2": point(), "y2": point(), "duration_ms": int(1, 10000) }), &["x1", "y1", "x2", "y2"])).device(),
        // Files
        t("push_file", "Push file", "Copy a file from this computer to the device's Download folder.", with_device(json!({ "path": path() }), &["path"])).device(),
        t("install_apk", "Install APK", "Install an APK file from this computer on a device.", with_device(json!({ "path": path() }), &["path"])).device(),
        // Emulators
        t("emulator_overview", "Emulators", "Android emulators (AVDs), their state and serial, installed images and SDK problems.", empty()).read(),
        t("emulator_snapshots", "Emulator snapshots", "Snapshots of an emulator.", name()).read(),
        t("emulator_backups", "Emulator backups", "Backups kept from destructive emulator operations.", empty()).read(),
        t("emulator_images", "System images", "Android system images that are installed or available to install.", empty()).read().online(),
        t("emulator_start", "Start emulator", "Start an emulator and wait until it has booted; cold skips the quick boot snapshot.", start()).repeatable(),
        t("emulator_stop", "Stop emulator", "Stop a running emulator, saving its quick boot state.", name()).repeatable(),
        t("emulator_restart", "Restart emulator", "Stop and start an emulator.", start()),
        t("emulator_optimize", "Optimize emulator", "Turn the low-resource tweaks of a running emulator on or off.", object(json!({ "name": text(100), "on": boolean() }), &["name", "on"])).repeatable(),
        t("emulator_create", "Create emulator", "Create an emulator from an installed system image; omitted config values use defaults.",
            object(json!({ "name": text(100), "image": text(200), "config": config_schema() }), &["name", "image", "config"])),
        t("emulator_rename", "Rename emulator", "Rename a stopped emulator.", names()),
        t("emulator_clone", "Clone emulator", "Copy a stopped emulator under a new name.", names()),
        t("emulator_edit", "Edit emulator", "Change settings of a stopped emulator. A new image or storage size erases its data and needs destructive operations allowed.",
            object(json!({ "name": text(100), "config": config_schema(), "image": text(200) }), &["name", "config"])),
        t("emulator_snapshot_save", "Save snapshot", "Save a snapshot of a running emulator.", snapshot()),
        t("emulator_image_install", "Install system image", "Download and install a system image package.", package()).online().repeatable(),
        t("emulator_delete", "Delete emulator", "Delete an emulator (a backup is kept).", name()).destroys(),
        t("emulator_wipe", "Wipe emulator", "Erase an emulator's apps and data (a backup is kept).", name()).destroys(),
        t("emulator_snapshot_restore", "Restore snapshot", "Restore a snapshot, replacing the current state of the emulator.", snapshot()).destroys(),
        t("emulator_snapshot_delete", "Delete snapshot", "Delete a snapshot.", snapshot()).destroys(),
        t("emulator_backup_restore", "Restore backup", "Restore an emulator from a backup, replacing its current data.", id()).destroys(),
        t("emulator_backup_delete", "Delete backup", "Permanently delete a backup.", id()).destroys(),
        t("emulator_image_uninstall", "Uninstall system image", "Uninstall a system image package.", package()).destroys(),
        t("emulator_open_screen", "Open emulator screen", "Mirror a running emulator in a scrcpy window.", name()),
        // Settings and appearance
        t("get_settings", "Get settings", "Every GUI setting, under the same keys set_settings takes.", empty()).read(),
        t("set_settings", "Change settings", "Change GUI settings (same keys as get_settings); the window updates immediately and all settings are returned. Changing scrcpy_path needs destructive operations allowed.", object(json!({ "settings": settings_schema() }), &["settings"])).repeatable(),
        t("get_mcp_status", "MCP status", "State of this MCP server, without its token. Its settings can only be changed in the GUI.", empty()).read(),
    ]
}

pub fn tools() -> &'static [Tool] {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(registry)
}

pub fn find(name: &str) -> Option<&'static Tool> {
    tools().iter().find(|t| t.name == name)
}

/// `press_key` names and the fixed `adb shell` arguments they stand for.
pub const KEYS: &[(&str, &[&str])] = &[
    ("home", &["input", "keyevent", "KEYCODE_HOME"]),
    ("back", &["input", "keyevent", "KEYCODE_BACK"]),
    ("app_switch", &["input", "keyevent", "KEYCODE_APP_SWITCH"]),
    ("power", &["input", "keyevent", "KEYCODE_POWER"]),
    ("volume_up", &["input", "keyevent", "KEYCODE_VOLUME_UP"]),
    ("volume_down", &["input", "keyevent", "KEYCODE_VOLUME_DOWN"]),
    ("menu", &["input", "keyevent", "KEYCODE_MENU"]),
    ("enter", &["input", "keyevent", "KEYCODE_ENTER"]),
    ("delete", &["input", "keyevent", "KEYCODE_DEL"]),
    ("tab", &["input", "keyevent", "KEYCODE_TAB"]),
    ("escape", &["input", "keyevent", "KEYCODE_ESCAPE"]),
    ("notifications", &["cmd", "statusbar", "expand-notifications"]),
    ("wake", &["input", "keyevent", "KEYCODE_WAKEUP"]),
    ("sleep", &["input", "keyevent", "KEYCODE_SLEEP"]),
];

// ---- validation ----

/// The subset of JSON Schema the registry uses.
pub fn validate(schema: &Value, value: &Value, field: &str) -> Result<(), ToolError> {
    let bad = |why: String| Err(ToolError::invalid(format!("'{field}' {why}")));
    let kind = schema["type"].as_str().unwrap_or("object");
    let typed = match kind {
        "object" => value.is_object(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        _ => false,
    };
    if !typed {
        return bad(format!("must be of type {kind}"));
    }
    if let Some(allowed) = schema["enum"].as_array() {
        if !allowed.contains(value) {
            return bad(format!("must be one of {}", Value::Array(allowed.clone())));
        }
    }
    if let Some(n) = value.as_f64() {
        if schema["minimum"].as_f64().is_some_and(|min| n < min) {
            return bad(format!("must be at least {}", schema["minimum"]));
        }
        if schema["maximum"].as_f64().is_some_and(|max| n > max) {
            return bad(format!("must be at most {}", schema["maximum"]));
        }
    }
    if let Some(s) = value.as_str() {
        let length = s.chars().count() as u64;
        if schema["minLength"].as_u64().is_some_and(|min| length < min) {
            return bad(format!("must have at least {} characters", schema["minLength"]));
        }
        if schema["maxLength"].as_u64().is_some_and(|max| length > max) {
            return bad(format!("must have at most {} characters", schema["maxLength"]));
        }
        match schema["format"].as_str() {
            Some("absolute-path") if !Path::new(s).is_absolute() => return bad("must be an absolute path".into()),
            Some("absolute-path-or-empty") if !(s.is_empty() || Path::new(s).is_absolute()) => {
                return bad("must be an absolute path, or empty".into())
            }
            Some("directory-or-empty") if !(s.is_empty() || Path::new(s).is_absolute() && Path::new(s).is_dir()) => {
                return bad("must be an existing absolute directory, or empty".into())
            }
            Some("color") if !(s.is_empty() || is_color(s)) => return bad("must be empty or #RRGGBB".into()),
            _ => {}
        }
    }
    if let Some(map) = value.as_object() {
        let inner = |key: &str| if field == "arguments" { key.to_string() } else { format!("{field}.{key}") };
        for key in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if !map.contains_key(key) {
                return Err(ToolError::invalid(format!("'{}' is required", inner(key))));
            }
        }
        for (key, item) in map {
            match schema["properties"].get(key) {
                Some(property) => validate(property, item, &inner(key))?,
                None => return Err(ToolError::invalid(format!("unknown argument '{}'", inner(key)))),
            }
        }
    }
    Ok(())
}

fn is_color(s: &str) -> bool {
    s.strip_prefix('#').is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A serial is one process argument that adb must not read as an option.
pub fn check_serial(serial: &str) -> Result<(), ToolError> {
    if serial.is_empty() || serial.starts_with('-') || serial.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ToolError::invalid(format!("'device' is not a valid serial: {serial:?}")));
    }
    Ok(())
}

/// `host`, `host:port` or `[ipv6]:port`.
pub fn check_address(address: &str) -> Result<(), ToolError> {
    let (host, port) = match address.strip_prefix('[').and_then(|a| a.split_once(']')) {
        Some((host, rest)) if rest.is_empty() || rest.starts_with(':') => {
            let ok = !host.is_empty() && host.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.');
            (ok, rest.strip_prefix(':'))
        }
        _ => {
            let (host, port) = match address.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (address, None),
            };
            let ok = !host.is_empty()
                && !host.starts_with('-')
                && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
            (ok, port)
        }
    };
    let port_ok = port.is_none_or(|p| p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|p| p > 0));
    if host && port_ok {
        Ok(())
    } else {
        Err(ToolError::invalid("'address' must be a host or ip address with an optional :port"))
    }
}

// ---- authorization ----

#[derive(Debug, Clone, Copy, Default)]
pub struct Permissions {
    pub destructive: bool,
    pub physical: bool,
}

const NO_DESTRUCTIVE: &str =
    "Destructive operations are disabled. Enable 'Allow destructive operations' in the ScrcpyGUI MCP Server panel.";
const NO_SCRCPY_PATH: &str = "Changing 'scrcpy_path' is disabled: it selects the programs ScrcpyGUI runs. \
Enable 'Allow destructive operations' in the ScrcpyGUI MCP Server panel.";
const NO_PHYSICAL: &str =
    "Physical devices are disabled. Enable 'Allow physical devices' in the ScrcpyGUI MCP Server panel.";

/// The serial a device tool acts on: the argument, else the active device.
pub fn resolve_device(argument: Option<&str>, active: Option<&str>, perms: Permissions) -> Result<String, ToolError> {
    let serial = argument
        .or(active.filter(|s| !s.is_empty()))
        .ok_or_else(|| ToolError::new("not_found", "No device: pass 'device' or select one in ScrcpyGUI."))?;
    check_serial(serial)?;
    if !perms.physical && !is_emulator_serial(serial) {
        return Err(ToolError::new("authorization_required", NO_PHYSICAL));
    }
    Ok(serial.to_string())
}

/// Without physical access, a console command must not pick its own device.
fn check_console(command: &str, perms: Permissions) -> Result<(), ToolError> {
    if perms.physical {
        return Ok(());
    }
    // Split exactly as `run_terminal_command` does.
    let parts = split_args(command).unwrap_or_else(|_| command.split_whitespace().map(String::from).collect());
    let first = parts.first().map(|p| p.to_lowercase()).unwrap_or_default();
    let selects = if first == "scrcpy" {
        parts.iter().skip(1).any(|p| match p.strip_prefix("--") {
            Some(long) => {
                let long = long.split('=').next().unwrap_or_default();
                // getopt also takes abbreviations.
                !long.is_empty()
                    && ["serial", "tcpip", "select-usb", "select-tcpip"]
                        .iter()
                        .any(|o| o.starts_with(long) || long.starts_with(o))
            }
            None => p.starts_with('-') && p.contains(['s', 'd', 'e']),
        })
    } else {
        let rest = &parts[usize::from(first == "adb")..];
        rest.first().is_some_and(|sub| {
            sub.starts_with('-') || ["connect", "disconnect", "pair", "reconnect"].contains(&sub.as_str())
        }) || rest.iter().any(|p| p == "-s" || p == "--serial")
    };
    if selects {
        return Err(ToolError::new(
            "authorization_required",
            format!("This command selects or connects a device itself; use the 'device' argument. {NO_PHYSICAL}"),
        ));
    }
    Ok(())
}

/// Everything that can be decided before doing anything.
pub fn check_call(tool: &Tool, args: &Value, perms: Permissions) -> Result<(), ToolError> {
    validate(&tool.schema, args, "arguments")?;
    if tool.destructive && !perms.destructive {
        return Err(ToolError::new("authorization_required", NO_DESTRUCTIVE));
    }
    let settings = match tool.name {
        "set_settings" => &args["settings"],
        "start_session" => &args["overrides"],
        _ => &Value::Null,
    };
    if settings.get("scrcpy_path").is_some() && !perms.destructive {
        return Err(ToolError::new("authorization_required", NO_SCRCPY_PATH));
    }
    match tool.target {
        Target::Device => {
            if let Some(serial) = args["device"].as_str() {
                resolve_device(Some(serial), None, perms)?;
            }
        }
        Target::Address => {
            check_address(args["address"].as_str().unwrap_or_default())?;
            if !perms.physical {
                return Err(ToolError::new("authorization_required", NO_PHYSICAL));
            }
        }
        Target::None => {}
    }
    match tool.name {
        "run_console_command" => check_console(args["command"].as_str().unwrap_or_default(), perms)?,
        "adb_pair" if !args["code"].as_str().unwrap_or_default().bytes().all(|b| b.is_ascii_digit()) => {
            return Err(ToolError::invalid("'code' must be 6 digits"));
        }
        _ => {}
    }
    Ok(())
}

// ---- adb helpers ----

/// The arguments for `adb shell input text`, one per call. The device shell reads
/// them, so each is single-quoted; `input` turns `%s` into a space, so a literal
/// "%s" is split over two calls.
pub fn input_text_args(text: &str) -> Result<Vec<String>, ToolError> {
    if !text.chars().all(|c| c == ' ' || c.is_ascii_graphic()) {
        return Err(ToolError::invalid("'text' may only contain printable ASCII (adb cannot type anything else)"));
    }
    let mut chunks: Vec<String> = Vec::new();
    for (i, part) in text.split("%s").enumerate() {
        if i > 0 {
            chunks.last_mut().expect("split yields a first part").push('%');
            chunks.push(format!("s{part}"));
        } else {
            chunks.push(part.to_string());
        }
    }
    Ok(chunks
        .iter()
        .filter(|c| !c.is_empty())
        .map(|c| format!("'{}'", c.replace('\'', r"'\''").replace(' ', "%s")))
        .collect())
}

// ---- JSON-RPC ----

pub enum Rpc {
    /// A notification or a response: nothing to answer.
    Accepted,
    /// `client` is the name and version from `initialize`.
    Reply { body: Value, client: Option<(String, Option<String>)> },
    Call { id: Value, name: String, arguments: Value },
}

pub fn response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Rpc {
    let body = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } });
    Rpc::Reply { body, client: None }
}

pub fn parse(body: &[u8]) -> Rpc {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return error(Value::Null, -32700, "Parse error");
    };
    let invalid = || error(Value::Null, -32600, "Invalid Request");
    if message["jsonrpc"] != "2.0" {
        return invalid();
    }
    let id = message.get("id").cloned();
    let Some(method) = message["method"].as_str() else {
        let is_response = id.is_some() && (message.get("result").is_some() || message.get("error").is_some());
        return if is_response { Rpc::Accepted } else { invalid() };
    };
    let Some(id) = id else { return Rpc::Accepted };
    if !(id.is_string() || id.is_number()) {
        return invalid();
    }
    let params = &message["params"];
    let reply = |result: Value| Rpc::Reply { body: response(id.clone(), result), client: None };
    match method {
        "initialize" => {
            let requested = params["protocolVersion"].as_str().unwrap_or_default();
            let version = if VERSIONS.contains(&requested) { requested } else { DEFAULT_VERSION };
            let info = &params["clientInfo"];
            let client = info["name"].as_str().map(|n| (n.to_string(), info["version"].as_str().map(String::from)));
            let body = response(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "scrcpy-gui", "title": "ScrcpyGUI", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                }),
            );
            Rpc::Reply { body, client }
        }
        "ping" => reply(json!({})),
        "tools/list" => reply(json!({ "tools": tools().iter().map(Tool::describe).collect::<Vec<_>>() })),
        "tools/call" => match params["name"].as_str().filter(|n| find(n).is_some()) {
            Some(name) => {
                let arguments = params.get("arguments").filter(|a| !a.is_null()).cloned().unwrap_or_else(|| json!({}));
                Rpc::Call { name: name.to_string(), arguments, id }
            }
            None => error(id, -32602, "Unknown tool"),
        },
        _ => error(id, -32601, "Method not found"),
    }
}
