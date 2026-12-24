//! The only way to see an emulator: a scrcpy mirror. Opening or closing it
//! never touches the emulator.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::Serialize;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::{process, runtime, sdk::Env, sdk::EXE, Error, Log, Result};

/// The GUI's identifier, which names its per-user data folder.
const APP_ID: &str = "com.kb.scrcpy-gui-v3";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub name: String,
    pub serial: String,
    pub pid: u32,
    pub already_open: bool,
}

/// Where Tauri puts the GUI's local data.
fn app_data_dir() -> Option<PathBuf> {
    let var = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))
    };
    base.map(|b| b.join(APP_ID))
}

/// The GUI's search order: its downloaded copy, one next to this program, PATH.
fn find_scrcpy() -> Result<PathBuf> {
    let own = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let bundled = [app_data_dir(), own].into_iter().flatten().map(|d| d.join("scrcpy-bin"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    bundled
        .chain(std::env::split_paths(&path))
        .map(|d| d.join(format!("scrcpy{EXE}")))
        .find(|p| p.is_file())
        .ok_or_else(|| Error::failed("scrcpy was not found: download it in ScrcpyGUI or put it on PATH"))
}

/// Whether these scrcpy arguments select the device `serial`.
fn mirrors(args: &[String], serial: &str) -> bool {
    args.windows(2).any(|w| (w[0] == "-s" || w[0] == "--serial") && w[1] == serial)
        || args.iter().any(|a| a.strip_prefix("--serial=").or_else(|| a.strip_prefix("-s")) == Some(serial))
}

fn open_window(serial: &str) -> Option<u32> {
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    system.processes().iter().find_map(|(pid, p)| {
        let name = p.name().to_string_lossy().to_lowercase();
        let args: Vec<String> = p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
        (p.thread_kind().is_none() && (name == "scrcpy" || name == "scrcpy.exe") && mirrors(&args, serial))
            .then(|| pid.as_u32())
    })
}

/// Mirrors a running, healthy emulator and returns once the window stays up.
pub fn open(env: &Env, name: &str, log: Log) -> Result<Screen> {
    let dir = PathBuf::from(runtime::find_avd(env, name)?.path);
    // So that two callers cannot open two windows.
    let _lock = runtime::lock_avd(&dir, log)?;
    let serial = runtime::healthy_serial(env, name)?;
    let screen = |pid, already_open| Screen { name: name.into(), serial: serial.clone(), pid, already_open };
    if let Some(pid) = open_window(&serial) {
        return Ok(screen(pid, true));
    }
    let scrcpy = find_scrcpy()?;
    let log_file = runtime::log_path(&dir, name).with_extension("scrcpy.log");
    std::fs::create_dir_all(log_file.parent().unwrap_or(Path::new(".")))?;
    let output = std::fs::File::create(&log_file)?;
    let mut command = process::command(&scrcpy);
    // --audio-dup: after a quick boot the default audio source fails and closes the mirror.
    command
        .args(["-s", &serial, &format!("--window-title={name}"), "--audio-dup"])
        .env("ADB", env.adb())
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(output);
    let mut child = runtime::spawn_detached(&mut command)?;
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        // Exit first, so that the log read after it is complete.
        let exited = child.try_wait()?;
        let text = String::from_utf8_lossy(&std::fs::read(&log_file).unwrap_or_default()).into_owned();
        match mirror_state(&text, exited.is_some(), Instant::now() >= end) {
            Mirror::Ready => return Ok(screen(child.id(), false)),
            Mirror::Wait => std::thread::sleep(Duration::from_millis(100)),
            Mirror::Failed => {
                // Left alive, it would be reported as "already open" from now on.
                let _ = child.kill();
                let _ = child.wait();
                let mut tail: Vec<&str> = text.lines().rev().take(5).collect();
                tail.reverse();
                let how = exited.map_or("did not show the screen".into(), |status| format!("exited ({status})"));
                return Err(Error::failed(format!("scrcpy {how}: {}; log: {}", tail.join(" | "), log_file.display())));
            }
        }
    }
}

#[derive(Debug, PartialEq)]
enum Mirror {
    Ready,
    Failed,
    Wait,
}

/// scrcpy may stay alive without ever showing anything, so its log decides.
fn mirror_state(log: &str, exited: bool, deadline: bool) -> Mirror {
    let has = |start: &str| log.lines().any(|l| l.starts_with(start));
    if exited || has("ERROR: Server connection failed") {
        Mirror::Failed
    } else if has("INFO: Renderer:") || has("INFO: Texture") {
        Mirror::Ready
    } else if !deadline {
        Mirror::Wait
    } else if has("ERROR:") {
        Mirror::Failed
    } else {
        // Nothing wrong was said; output to a file can be block-buffered.
        Mirror::Ready
    }
}

#[cfg(test)]
mod tests {
    use super::{mirror_state, mirrors, Mirror};

    #[test]
    fn a_mirror_is_up_only_when_scrcpy_says_so() {
        let up = "INFO: Renderer: direct3d11\r\nINFO: Texture: 1080x2400\r\n";
        let no_adb = "ERROR: \"adb devices -l\" returned with value 101\r\nERROR: Server connection failed\r\n";
        let audio = "ERROR: Audio disabled\r\n";
        let cases = [
            (up, false, false, Mirror::Ready),
            ("INFO: Texture: 720x1600", false, false, Mirror::Ready),
            (up, true, false, Mirror::Failed),
            ("", true, false, Mirror::Failed),
            (no_adb, false, false, Mirror::Failed),
            ("", false, false, Mirror::Wait),
            (audio, false, false, Mirror::Wait),
            (audio, false, true, Mirror::Failed),
            ("", false, true, Mirror::Ready),
        ];
        for (log, exited, deadline, expected) in cases {
            assert_eq!(mirror_state(log, exited, deadline), expected, "{log:?} {exited} {deadline}");
        }
    }

    #[test]
    fn an_open_window_is_found_by_its_serial() {
        let args = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
        for line in ["scrcpy -s emulator-5580", "scrcpy --serial emulator-5580", "scrcpy --serial=emulator-5580 -w", "scrcpy -semulator-5580"] {
            assert!(mirrors(&args(line), "emulator-5580"), "{line}");
        }
        for line in ["scrcpy -s emulator-5582", "scrcpy --window-title=emulator-5580", "scrcpy -s emulator-55801"] {
            assert!(!mirrors(&args(line), "emulator-5580"), "{line}");
        }
    }
}
