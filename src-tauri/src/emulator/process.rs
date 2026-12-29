//! Running emulator processes and time-limited child commands (adb).

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Once};
use std::time::{Duration, Instant};

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::{
    sdk::{self, Env},
    Error, Mode, Result,
};

#[derive(Debug, Clone)]
pub struct EmuProcess {
    pub avd: String,
    /// The launcher when there is one, otherwise the QEMU process.
    pub pid: u32,
    pub qemu_pid: Option<u32>,
    /// Every process of this emulator instance.
    pub pids: Vec<u32>,
    /// Console port; adb uses `port + 1`.
    pub port: Option<u16>,
    pub mode: Mode,
    /// Unix seconds.
    pub start_time: u64,
}

impl EmuProcess {
    pub fn serial(&self) -> Option<String> {
        self.port.map(serial)
    }
}

pub fn serial(port: u16) -> String {
    format!("emulator-{port}")
}

#[derive(Debug, Default, PartialEq)]
pub struct CommandLine {
    pub avd: Option<String>,
    pub port: Option<u16>,
    pub headless: bool,
}

pub fn parse_command_line(args: &[String]) -> CommandLine {
    let mut out = CommandLine::default();
    let mut it = args.iter().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-avd" => out.avd = it.next().cloned(),
            "-port" => out.port = it.next().and_then(|v| v.parse().ok()),
            "-ports" => {
                out.port = it.next().and_then(|v| v.split(',').next()?.parse().ok());
            }
            "-no-window" => out.headless = true,
            a => {
                if let Some(name) = a.strip_prefix('@') {
                    out.avd = Some(name.to_string());
                }
            }
        }
    }
    out
}

/// Whether a process with this environment (`KEY=value`) uses the AVDs in
/// `home`. An unreadable environment cannot rule the process out.
fn same_home(environ: &[String], home: &Path) -> bool {
    let var = |key: &str| {
        environ.iter().find_map(|line| {
            let (k, v) = line.split_once('=')?;
            let same = if cfg!(windows) { k.eq_ignore_ascii_case(key) } else { k == key };
            (same && !v.is_empty()).then(|| v.to_string())
        })
    };
    let Some(theirs) = sdk::resolve_avd_home(&var) else {
        return true;
    };
    same_folder(&theirs, home)
}

fn same_folder(a: &Path, b: &Path) -> bool {
    let normal = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.components().collect());
        let p = p.to_string_lossy().into_owned();
        if cfg!(windows) {
            p.to_lowercase()
        } else {
            p
        }
    };
    normal(a) == normal(b)
}

/// Every emulator, or only those using the AVDs in `home`.
fn raw_scan(home: Option<&Path>) -> Vec<EmuProcess> {
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_environ(UpdateKind::Always),
    );
    let mut out: Vec<EmuProcess> = Vec::new();
    for (pid, p) in system.processes() {
        let name = p.name().to_string_lossy().to_lowercase();
        let qemu = name.starts_with("qemu-system");
        if p.thread_kind().is_some() || !(qemu || name.starts_with("emulator")) {
            continue;
        }
        let args: Vec<String> = p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let cmd = parse_command_line(&args);
        let Some(avd) = cmd.avd else { continue };
        if let Some(home) = home {
            let environ: Vec<String> = p.environ().iter().map(|v| v.to_string_lossy().into_owned()).collect();
            if !same_home(&environ, home) {
                continue;
            }
        }
        let headless = cmd.headless || name.contains("headless");
        let pid = pid.as_u32();
        let entry = match out.iter().position(|e| e.avd == avd) {
            Some(i) => &mut out[i],
            None => {
                out.push(EmuProcess {
                    avd,
                    pid,
                    qemu_pid: None,
                    pids: Vec::new(),
                    port: None,
                    mode: Mode::Windowed,
                    start_time: p.start_time(),
                });
                out.last_mut().unwrap()
            }
        };
        entry.pids.push(pid);
        if qemu {
            entry.qemu_pid = Some(pid);
        } else {
            entry.pid = pid;
        }
        entry.port = entry.port.or(cmd.port);
        if headless {
            entry.mode = Mode::Headless;
        }
        entry.start_time = entry.start_time.min(p.start_time());
    }
    out
}

/// Console ports claimed by any emulator, whichever AVD home it uses.
pub fn claimed_ports() -> Vec<u16> {
    raw_scan(None).iter().filter_map(|p| p.port).collect()
}

/// The emulators of this AVD home, with the console port of those started without `-port`
/// resolved by asking each emulator serial for its AVD name.
pub fn scan(env: &Env) -> Vec<EmuProcess> {
    let mut out = raw_scan(Some(&env.avd_home));
    if out.iter().any(|p| p.port.is_none()) {
        let claimed = claimed_ports();
        for serial in devices(env).unwrap_or_default().iter().map(|d| d.0.as_str()) {
            let Some(port) = serial.strip_prefix("emulator-").and_then(|p| p.parse().ok()) else {
                continue;
            };
            if claimed.contains(&port) {
                continue;
            }
            let Ok(reply) = adb(env, serial, &["emu", "avd", "name"], 5) else { continue };
            let name = reply.lines().next().unwrap_or("").trim();
            if let Some(p) = out.iter_mut().find(|p| p.port.is_none() && p.avd == name) {
                // Another home may hold the same name; the console knows the folder.
                let folder = adb(env, serial, &["emu", "avd", "path"], 5).unwrap_or_default();
                let home = Path::new(folder.lines().next().unwrap_or("").trim()).parent();
                if home.is_none_or(|h| h.as_os_str().is_empty() || same_folder(h, &env.avd_home)) {
                    p.port = Some(port);
                }
            }
        }
    }
    out
}

/// The AVD name behind each emulator serial, whichever AVD home it uses; the
/// serial itself when no process tells.
pub fn names(env: &Env, serials: &[String]) -> Vec<(String, String)> {
    let found = raw_scan(None);
    serials
        .iter()
        .map(|serial| {
            let name = name_for(serial, &found, || {
                adb(env, serial, &["emu", "avd", "name"], 5).ok()?.lines().next().map(|l| l.trim().to_string())
            });
            (serial.clone(), name)
        })
        .collect()
}

/// `console` is asked only when some emulator was started without `-port`.
fn name_for(wanted: &str, found: &[EmuProcess], console: impl FnOnce() -> Option<String>) -> String {
    if let Some(p) = found.iter().find(|p| p.serial().as_deref() == Some(wanted)) {
        return p.avd.clone();
    }
    let portless = |name: &String| found.iter().any(|p| p.port.is_none() && &p.avd == name);
    found
        .iter()
        .any(|p| p.port.is_none())
        .then(console)
        .flatten()
        .filter(portless)
        .unwrap_or_else(|| wanted.to_string())
}

pub fn find(env: &Env, name: &str) -> Option<EmuProcess> {
    scan(env).into_iter().find(|p| p.avd == name)
}

/// Whether any process of this AVD exists (no adb involved).
pub fn exists(env: &Env, name: &str) -> bool {
    raw_scan(Some(&env.avd_home)).iter().any(|p| p.avd == name)
}

/// Force-kills the processes that belong to this AVD right now (re-scanned, so
/// a recycled PID is never hit).
pub fn kill(env: &Env, name: &str) {
    let pids: Vec<u32> = raw_scan(Some(&env.avd_home)).into_iter().filter(|p| p.avd == name).flat_map(|p| p.pids).collect();
    let Ok(mut system) = System::new() else {
        return;
    };
    system.refresh_processes(ProcessesToUpdate::All, true);
    for pid in pids {
        if let Some(p) = system.process(sysinfo::Pid::from_u32(pid)) {
            p.kill();
        }
    }
}

/// Variables naming Android folders. One that points nowhere (a removed drive)
/// makes the emulator retry forever, so child processes do not get it.
const HOME_VARS: [&str; 4] = ["ANDROID_USER_HOME", "ANDROID_EMULATOR_HOME", "ANDROID_PREFS_ROOT", "ANDROID_SDK_HOME"];

/// A command that never opens a console window.
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    for var in HOME_VARS {
        if std::env::var_os(var).is_some_and(|dir| !Path::new(&dir).is_dir()) {
            cmd.env_remove(var);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Runs to completion or kills the child. Returns (success, stdout + stderr).
pub fn run(cmd: &mut Command, timeout: Duration) -> Result<(bool, String)> {
    run_with(cmd, None, timeout)
}

/// `run`, with `input` written to the child's stdin.
pub fn run_with(cmd: &mut Command, input: Option<&str>, timeout: Duration) -> Result<(bool, String)> {
    let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    let mut child = cmd.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    if let (Some(mut pipe), Some(input)) = (child.stdin.take(), input) {
        let input = input.to_string();
        std::thread::spawn(move || std::io::Write::write_all(&mut pipe, input.as_bytes()));
    }
    let (tx, rx) = mpsc::channel();
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|p| Box::new(p) as _),
        child.stderr.take().map(|p| Box::new(p) as _),
    ];
    for (i, pipe) in pipes.into_iter().flatten().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut pipe = pipe;
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx.send((i, buf));
        });
    }
    drop(tx);
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::failed(format!("{:?} timed out", cmd.get_program())));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // A grandchild may keep a pipe open, so reading is time-limited too.
    let mut out = [Vec::new(), Vec::new()];
    for _ in 0..2 {
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok((i, buf)) => out[i] = buf,
            Err(_) => break,
        }
    }
    Ok((status.success(), String::from_utf8_lossy(&out.concat()).trim().to_string()))
}

/// Started once with null stdio so the long-lived server cannot inherit a pipe.
fn ensure_server(env: &Env) {
    static START: Once = Once::new();
    START.call_once(|| {
        let Ok(mut child) = command(&env.adb())
            .arg("start-server")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

/// One adb call pinned to `serial`; there is deliberately no unpinned variant.
pub fn adb(env: &Env, serial: &str, args: &[&str], timeout_secs: u64) -> Result<String> {
    ensure_server(env);
    let mut cmd = command(&env.adb());
    cmd.arg("-s").arg(serial).args(args);
    let (ok, out) = run(&mut cmd, Duration::from_secs(timeout_secs))?;
    if ok {
        Ok(out)
    } else {
        Err(Error::failed(format!("adb {} failed: {out}", args.join(" "))))
    }
}

/// Read-only listing of attached devices as (serial, state).
pub fn devices(env: &Env) -> Result<Vec<(String, String)>> {
    ensure_server(env);
    let mut cmd = command(&env.adb());
    cmd.arg("devices");
    let (ok, out) = run(&mut cmd, Duration::from_secs(10))?;
    if !ok {
        return Err(Error::failed(format!("adb devices failed: {out}")));
    }
    Ok(parse_devices(&out))
}

fn parse_devices(out: &str) -> Vec<(String, String)> {
    out.lines()
        .skip_while(|l| !l.starts_with("List of devices"))
        .skip(1)
        .filter_map(|l| l.split_once('\t'))
        .map(|(s, state)| (s.trim().to_string(), state.trim().to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> CommandLine {
        parse_command_line(&line.split(' ').map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn command_lines() {
        let c = parse("qemu-system-x86_64 -avd a.b -port 5580 -no-window");
        assert_eq!((c.avd.as_deref(), c.port, c.headless), (Some("a.b"), Some(5580), true));
        let c = parse("emulator @x -ports 5582,5583");
        assert_eq!((c.avd.as_deref(), c.port, c.headless), (Some("x"), Some(5582), false));
        assert_eq!(parse("emulator -list-avds"), CommandLine::default());
    }

    #[test]
    fn only_a_readable_different_home_excludes_a_process() {
        let root = crate::emulator::testutil::temp_dir("homes");
        let (mine, other) = (root.join("mine"), root.join("other"));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let env = |k: &str, v: &Path| vec![format!("{k}={}", v.display())];
        assert!(same_home(&env("ANDROID_AVD_HOME", &mine), &mine));
        assert!(same_home(&env("ANDROID_AVD_HOME", &mine.join("")), &mine));
        assert!(!same_home(&env("ANDROID_AVD_HOME", &other), &mine));
        // The same candidate order as discovery: a stale variable is skipped.
        let stale = [env("ANDROID_AVD_HOME", &root.join("gone")), env("ANDROID_USER_HOME", &root)].concat();
        assert!(!same_home(&stale, &mine));
        assert!(same_home(&[], &mine));
        assert!(same_home(&["PATH=x".into()], &mine));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn device_list() {
        let out = "* daemon started\nList of devices attached\nemulator-5580\tdevice\nR58M\tunauthorized\n";
        assert_eq!(
            parse_devices(out),
            [("emulator-5580".into(), "device".into()), ("R58M".into(), "unauthorized".into())]
        );
    }

    #[test]
    fn a_serial_is_named_after_its_avd() {
        let process = |avd: &str, port| EmuProcess {
            avd: avd.into(),
            pid: 1,
            qemu_pid: None,
            pids: vec![1],
            port,
            mode: Mode::Headless,
            start_time: 0,
        };
        let found = [process("my_avd", Some(5580)), process("studio", None)];
        assert_eq!(name_for("emulator-5580", &found, || None), "my_avd");
        assert_eq!(name_for("emulator-5554", &found, || Some("studio".into())), "studio");
        for reply in [None, Some("OK".to_string()), Some("my_avd".to_string())] {
            assert_eq!(name_for("emulator-5554", &found, || reply), "emulator-5554");
        }
        assert_eq!(name_for("emulator-5554", &[], || panic!("asked")), "emulator-5554");
    }
}
