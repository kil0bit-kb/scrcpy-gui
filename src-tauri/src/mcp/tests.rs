use std::collections::HashSet;

use serde_json::{json, Value};

use super::protocol::{self, *};
use super::{load_config, record, save_config, TOKEN_LEN};

fn reply(body: &str) -> Value {
    match parse(body.as_bytes()) {
        Rpc::Reply { body, .. } => body,
        _ => panic!("no reply to {body}"),
    }
}

fn request(method: &str, params: Value) -> Value {
    reply(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }).to_string())
}

const ALL: Permissions = Permissions { destructive: true, physical: true };
const NONE: Permissions = Permissions { destructive: false, physical: false };

fn check(name: &str, args: Value, perms: Permissions) -> Result<(), ToolError> {
    check_call(find(name).expect(name), &args, perms)
}

#[test]
fn json_rpc_errors_and_notifications() {
    assert_eq!(reply("{nope")["error"]["code"], -32700);
    for bad in ["[]", "1", "{}", r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#, r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#] {
        assert_eq!(reply(bad)["error"]["code"], -32600, "{bad}");
    }
    assert_eq!(request("resources/list", json!({}))["error"]["code"], -32601);
    assert_eq!(request("ping", json!({}))["result"], json!({}));
    for silent in [r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, r#"{"jsonrpc":"2.0","id":3,"result":{}}"#] {
        assert!(matches!(parse(silent.as_bytes()), Rpc::Accepted), "{silent}");
    }
}

#[test]
fn initialize_negotiates_the_version() {
    for version in ["2024-11-05", "2025-06-18", "2026-07-28"] {
        assert_eq!(request("initialize", json!({ "protocolVersion": version }))["result"]["protocolVersion"], version);
    }
    let unknown = request("initialize", json!({ "protocolVersion": "1999-01-01" }));
    assert_eq!(unknown["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(unknown["result"]["capabilities"], json!({ "tools": {} }));
}

#[test]
fn every_tool_has_a_valid_schema_and_a_unique_name() {
    let listed = request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    assert_eq!(listed.len(), tools().len());
    let mut names = HashSet::new();
    for tool in &listed {
        let name = tool["name"].as_str().unwrap();
        assert!(names.insert(name.to_string()), "{name} twice");
        assert!(name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{name}");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object", "{name}");
        assert_eq!(schema["additionalProperties"], false, "{name}");
        for key in schema["required"].as_array().unwrap() {
            assert!(schema["properties"].get(key.as_str().unwrap()).is_some(), "{name}: {key}");
        }
        assert!(tool["title"].is_string() && tool["description"].is_string());
    }
    assert_eq!(listed.len(), 51);
}

#[test]
fn unknown_tool_is_invalid_params() {
    assert_eq!(request("tools/call", json!({ "name": "nope" }))["error"]["code"], -32602);
    assert_eq!(request("tools/call", json!({}))["error"]["code"], -32602);
    let known = json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/call", "params": { "name": "tap" } });
    assert!(matches!(parse(known.to_string().as_bytes()), Rpc::Call { arguments, .. } if arguments == json!({})));
}

#[test]
fn arguments_are_validated() {
    let bad = |name: &str, args: Value, field: &str| {
        let e = check(name, args.clone(), ALL).expect_err(&args.to_string());
        assert_eq!(e.code, "invalid_arguments", "{args}");
        assert!(e.message.contains(field), "{args}: {}", e.message);
    };
    bad("set_settings", json!({}), "settings");
    bad("set_settings", json!({ "settings": { "bitrate": 51 } }), "settings.bitrate");
    bad("set_settings", json!({ "settings": { "bitrate": "8" } }), "settings.bitrate");
    bad("set_settings", json!({ "settings": { "fps": 45 } }), "settings.fps");
    bad("set_settings", json!({ "settings": { "background_color": "red" } }), "background_color");
    bad("set_settings", json!({ "settings": { "record_path": "videos" } }), "record_path");
    bad("set_settings", json!({ "settings": { "allow_destructive": true } }), "allow_destructive");
    bad("tap", json!({ "x": 1 }), "y");
    bad("tap", json!({ "x": 1, "y": 10001 }), "y");
    bad("tap", json!({ "x": 1.5, "y": 1 }), "x");
    bad("tap", json!({ "x": 1, "y": 1, "z": 1 }), "z");
    bad("emulator_start", json!({}), "name");
    bad("emulator_start", json!({ "name": "a", "cold": "yes" }), "cold");
    bad("emulator_start", json!({ "name": "a", "port": 5554 }), "port");
    bad("adb_pair", json!({ "address": "10.0.0.2:4000", "code": "12345a" }), "code");
    let settings = json!({ "settings": { "fps": 0, "camera_zoom": 2.5, "screen_off": true, "background_color": "#a0B1c2", "record": false } });
    assert_eq!(check("set_settings", settings.clone(), NONE), Ok(()));
    let gui = gui_settings(settings["settings"].as_object().unwrap());
    assert_eq!(gui["fps"], Value::Null);
    assert_eq!(gui["cameraZoom"], 2.5);
    assert_eq!(gui["turnOff"], true);
    assert_eq!(gui.len(), 5);
}

#[test]
fn settings_read_back_under_the_tool_names() {
    let defaults = tool_settings(&json!({}));
    let schema = find("set_settings").unwrap().schema["properties"]["settings"].clone();
    let names = schema["properties"].as_object().unwrap();
    let defaults_map = defaults.as_object().unwrap();
    assert_eq!(defaults_map.keys().collect::<Vec<_>>(), names.keys().collect::<Vec<_>>());
    for (name, value) in defaults_map {
        assert_eq!(validate(&names[name], value, name), Ok(()), "{name}");
    }
    assert_eq!((&defaults["fps"], &defaults["bitrate"], &defaults["vsync"]), (&json!(0), &json!(8), &json!(true)));

    let gui = json!({ "fps": null, "res": "1280", "turnOff": true, "codec": "old", "device": "x", "windowX": 5 });
    let read = tool_settings(&gui);
    assert_eq!(read["fps"], 0);
    assert_eq!(read["resolution"], "1280");
    assert_eq!(read["screen_off"], true);
    assert_eq!(read["codec"], "old"); // outside the enum: passed through
    assert!(read.as_object().unwrap().keys().all(|k| names.contains_key(k)));

    // Round trip: what was read is accepted and reads back the same.
    assert_eq!(check("set_settings", json!({ "settings": defaults }), ALL), Ok(()));
    assert_eq!(tool_settings(&Value::Object(gui_settings(defaults_map))), defaults);
}

#[test]
fn destructive_gate() {
    for tool in tools().iter().filter(|t| t.destructive) {
        assert!(!tool.read_only, "{}", tool.name);
    }
    let args = json!({ "name": "pixel" });
    let e = check("emulator_wipe", args.clone(), NONE).unwrap_err();
    assert_eq!(e.code, "authorization_required");
    assert_eq!(e.message, "Destructive operations are disabled. Enable 'Allow destructive operations' in the ScrcpyGUI MCP Server panel.");
    assert_eq!(check("emulator_wipe", args, ALL), Ok(()));
}

#[test]
fn scrcpy_path_needs_the_destructive_permission() {
    let no_destructive = Permissions { destructive: false, physical: true };
    let dir = std::env::temp_dir();
    for path in [json!(dir), json!("")] {
        for (tool, args) in [
            ("set_settings", json!({ "settings": { "scrcpy_path": path, "fps": 60 } })),
            ("start_session", json!({ "device": "emulator-5554", "overrides": { "scrcpy_path": path } })),
        ] {
            let e = check(tool, args.clone(), no_destructive).unwrap_err();
            assert_eq!(e.code, "authorization_required", "{args}");
            assert!(e.message.contains("'scrcpy_path'"), "{}", e.message);
            assert_eq!(check(tool, args, ALL), Ok(()));
        }
    }
    assert_eq!(check("set_settings", json!({ "settings": { "fps": 60 } }), NONE), Ok(()));
    let other = json!({ "device": "emulator-5554", "overrides": { "fps": 60 } });
    assert_eq!(check("start_session", other, NONE), Ok(()));
}

#[test]
fn physical_gate() {
    let tap = |device: &str, perms| check("tap", json!({ "device": device, "x": 1, "y": 1 }), perms);
    assert_eq!(tap("R5CT", NONE).unwrap_err().code, "authorization_required");
    assert_eq!(tap("192.168.0.2:5555", NONE).unwrap_err().code, "authorization_required");
    assert_eq!(tap("emulator-x", NONE).unwrap_err().code, "authorization_required");
    assert_eq!(tap("emulator-5554", NONE), Ok(()));
    assert_eq!(tap("R5CT", ALL), Ok(()));
    // No `device` argument: decided on the active device.
    assert_eq!(resolve_device(None, Some("R5CT"), NONE).unwrap_err().code, "authorization_required");
    assert_eq!(resolve_device(None, Some("emulator-5556"), NONE).unwrap(), "emulator-5556");
    assert_eq!(resolve_device(None, Some("R5CT"), ALL).unwrap(), "R5CT");
    assert_eq!(resolve_device(None, Some(""), ALL).unwrap_err().code, "not_found");
    assert_eq!(resolve_device(None, None, ALL).unwrap_err().code, "not_found");
    let address = json!({ "address": "127.0.0.1:5555" });
    assert_eq!(check("adb_connect", address.clone(), NONE).unwrap_err().code, "authorization_required");
    assert_eq!(check("adb_connect", address, ALL), Ok(()));
}

#[test]
fn console_commands_cannot_leave_the_emulator() {
    let emulators = Permissions { destructive: true, physical: false };
    let run = |command: &str, perms| {
        check("run_console_command", json!({ "device": "emulator-5554", "command": command }), perms)
    };
    for ok in ["shell ls -d /sdcard", "adb logcat -d", "devices", "scrcpy --no-audio -m1024"] {
        assert_eq!(run(ok, emulators), Ok(()), "{ok}");
    }
    for bad in [
        "-s R5CT shell ls", "adb -sR5CT shell ls", "-d shell ls", "adb -t 2 shell ls", "shell getprop -s",
        "connect 10.0.0.2", "scrcpy -s R5CT", "scrcpy --serial=R5CT", "scrcpy --ser R5CT", "scrcpy -d",
        "scrcpy --tcpip=10.0.0.2", "\"scrcpy\" --select-usb",
    ] {
        assert_eq!(run(bad, emulators).map_err(|e| e.code), Err("authorization_required"), "{bad}");
        assert_eq!(run(bad, ALL), Ok(()), "{bad}");
    }
}

#[test]
fn serials_addresses_and_paths() {
    for bad in ["", "-d", "a b", "a\nb", "a\0"] {
        assert!(check_serial(bad).is_err(), "{bad:?}");
    }
    for ok in ["emulator-5554", "192.168.0.2:5555", "adb-X._adb-tls-connect._tcp"] {
        assert!(check_serial(ok).is_ok(), "{ok}");
    }
    for ok in ["phone.local", "10.0.0.2:5555", "[fe80::1]:5555"] {
        assert!(check_address(ok).is_ok(), "{ok}");
    }
    for bad in ["", "-x", "a b", "a;b", "a:0", "a:99999", "a:+1", "[]:5", "[::1]x"] {
        assert!(check_address(bad).is_err(), "{bad:?}");
    }
    assert!(check("push_file", json!({ "device": "emulator-5554", "path": "a.txt" }), ALL).is_err());
    let absolute = std::env::temp_dir().join("a.txt");
    assert!(check("push_file", json!({ "device": "emulator-5554", "path": absolute }), ALL).is_ok());
}

#[test]
fn input_text_is_quoted_for_the_device_shell() {
    let args = |text: &str| protocol::input_text_args(text).unwrap();
    assert_eq!(args("hello world"), ["'hello%sworld'"]);
    assert_eq!(args("a'b; rm $X `y`"), [r"'a'\''b;%srm%s$X%s`y`'"]);
    assert_eq!(args("100%sure"), ["'100%'", "'sure'"]);
    assert_eq!(args("%s%s"), ["'%'", "'s%'", "'s'"]);
    assert!(protocol::input_text_args("a\nb").is_err());
    assert!(protocol::input_text_args("é").is_err());
}

#[test]
fn config_survives_a_missing_or_corrupt_file() {
    let dir = crate::emulator::testutil::temp_dir("mcp");
    let path = dir.join("mcp.json");
    let (first, unsaved) = load_config(&path);
    assert!(unsaved && !first.enabled && !first.allow_destructive && !first.allow_physical);
    assert_eq!((first.port, first.token.len()), (47821, TOKEN_LEN));
    save_config(&path, &first).unwrap();
    let (again, unsaved) = load_config(&path);
    assert!(!unsaved);
    assert_eq!(again.token, first.token);
    for corrupt in ["{not json", r#"{"enabled":true,"token":""}"#] {
        std::fs::write(&path, corrupt).unwrap();
        let (config, unsaved) = load_config(&path);
        assert!(unsaved && config.token.len() == TOKEN_LEN && config.token != first.token, "{corrupt}");
        assert!(!config.allow_destructive);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn clients_are_tracked_by_name_then_user_agent() {
    let mut clients = Vec::new();
    assert!(record(&mut clients, "node", Some(("agent".into(), Some("1".into()))), 1000));
    assert!(!record(&mut clients, "node", None, 2000));
    assert_eq!((clients.len(), clients[0].name.as_str(), clients[0].requests), (1, "agent", 2));
    assert!(record(&mut clients, "", None, 3000));
    assert_eq!(clients[1].name, "unknown");
    record(&mut clients, "curl", None, 2000 + super::CONNECTED_MS);
    assert_eq!(clients.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["unknown", "curl"]);
    // `initialize` after another request renames the entry: that must be shown at once.
    let now = 3000 + super::CONNECTED_MS;
    let info = |version: &str| Some(("agent".to_string(), Some(version.to_string())));
    assert!(record(&mut clients, "curl", info("1"), now));
    assert!(!record(&mut clients, "curl", info("1"), now));
    assert!(record(&mut clients, "curl", info("2"), now));
}
