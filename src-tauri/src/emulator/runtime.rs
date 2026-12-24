//! Start, stop, recovery and tuning of one AVD.
//!
//! Quick Boot rule: a `default_boot` snapshot contains the disk, so loading one
//! that is older than the disk would roll user data back. A clean stop records
//! the snapshot, disk and config timestamps; only an exact match quick boots.

use std::cell::{Cell, RefCell};
use std::collections::{btree_map::Entry, BTreeMap};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::process::{self, adb, EmuProcess};
use super::{avd, sdk::Env, Avd, AvdState, Error, ErrorKind, Log, Result, StartResult};

/// How long an emulator that has not reported its boot may still be booting.
const BOOT_GRACE_SECS: u64 = 180;
const FIRST_PORT: u16 = 5554;
const LAST_PORT: u16 = 5682;
pub(super) const MARKER: &str = "scrcpy-emu.json";
const BOOTED: &str = "Boot completed";
/// A healthy boot logs kilobytes; far more means the emulator is looping.
const LOG_LIMIT: u64 = 100 << 20;

#[derive(Debug, Clone)]
pub struct StartOptions {
    pub cold: bool,
    pub port: Option<u16>,
    pub gpu: Option<String>,
    /// Host ports to `adb reverse` into the guest.
    pub reverse: Vec<u16>,
    /// Refuse while any other adb device is attached.
    pub exclusive: bool,
    /// Per boot attempt.
    pub timeout: Duration,
}

impl Default for StartOptions {
    fn default() -> Self {
        Self {
            cold: false,
            port: None,
            gpu: None,
            reverse: Vec::new(),
            exclusive: false,
            timeout: Duration::from_secs(BOOT_GRACE_SECS),
        }
    }
}

fn work_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join("scrcpy-emu");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Same-named AVDs in different homes get different logs.
pub fn log_path(dir: &Path, name: &str) -> PathBuf {
    std::env::temp_dir().join("scrcpy-emu").join(format!("{name}-{:08x}.log", folder_hash(dir) as u32))
}

/// Cross-process lock, released when the returned file is dropped.
fn lock(file: &str, log: Log) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(work_dir()?.join(file))?;
    if file.try_lock().is_err() {
        log("waiting for another emulator operation to finish");
        file.lock()?;
    }
    Ok(file)
}

/// One lock per AVD folder; every operation that changes an AVD holds it.
pub fn lock_avd(dir: &Path, log: Log) -> Result<File> {
    lock(&format!("avd-{:016x}.lock", folder_hash(dir)), log)
}

fn folder_hash(dir: &Path) -> u64 {
    let mut key = dir.display().to_string();
    if cfg!(windows) {
        key = key.to_lowercase().replace('/', "\\");
    }
    // FNV-1a: stable between the GUI and the CLI builds.
    key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Locks two AVD folders in a fixed order, so two callers cannot deadlock.
pub fn lock_two(a: &Path, b: &Path, log: Log) -> Result<(File, Option<File>)> {
    let (first, second) = if folder_hash(a) <= folder_hash(b) { (a, b) } else { (b, a) };
    let one = lock_avd(first, log)?;
    let two = (folder_hash(a) != folder_hash(b)).then(|| lock_avd(second, log)).transpose()?;
    Ok((one, two))
}

pub fn find_avd(env: &Env, name: &str) -> Result<Avd> {
    avd::validate_name(name)?;
    avd::scan_disk(env)
        .0
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(|| Error::usage(format!("no AVD named '{name}' in {}", env.avd_home.display())))
}

/// What keeps the guest from being healthy, in adb's own words.
fn probe(env: &Env, serial: &str) -> std::result::Result<(), String> {
    let check = |args: &[&str], secs, ok: fn(&str) -> bool| match adb(env, serial, args, secs) {
        Ok(reply) if ok(&reply) => Ok(()),
        Ok(reply) => Err(format!("{}: '{reply}'", args.join(" "))),
        Err(e) => Err(e.to_string()),
    };
    check(&["get-state"], 5, |o| o == "device")?;
    check(&["shell", "getprop", "sys.boot_completed"], 5, |o| o == "1")?;
    check(&["shell", "pm", "path", "android"], 10, |o| o.starts_with("package:"))
}

pub fn is_healthy(env: &Env, serial: &str) -> bool {
    probe(env, serial).is_ok()
}

fn healthy(env: &Env, p: &EmuProcess) -> bool {
    p.serial().is_some_and(|s| is_healthy(env, &s))
}

fn age_secs(p: &EmuProcess) -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().saturating_sub(p.start_time))
}

/// Our own log says this instance finished booting, so silence now means hung.
fn has_booted(dir: &Path, p: &EmuProcess) -> bool {
    let path = log_path(dir, &p.avd);
    let newer = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .is_ok_and(|m| m > UNIX_EPOCH + Duration::from_secs(p.start_time));
    newer && std::fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(BOOTED))
}

pub fn apply_process(env: &Env, avd: &mut Avd, p: &EmuProcess) {
    avd.mode = Some(p.mode);
    avd.pid = Some(p.qemu_pid.unwrap_or(p.pid));
    avd.serial = p.serial();
    avd.adb_port = p.port.map(|port| port + 1);
    avd.maestro_args = avd.adb_port.map(|port| {
        let port = port.to_string();
        ["--host", "localhost", "--port", &port, "--device", &format!("localhost:{port}")]
            .map(String::from)
            .to_vec()
    });
    avd.state = if healthy(env, p) {
        AvdState::Running
    } else if age_secs(p) < BOOT_GRACE_SECS && !has_booted(Path::new(&avd.path), p) {
        AvdState::Booting
    } else {
        AvdState::Unhealthy
    };
}

pub fn status(env: &Env, name: &str) -> Result<Avd> {
    let mut avd = find_avd(env, name)?;
    if let Some(p) = process::find(env, name) {
        apply_process(env, &mut avd, &p);
    }
    Ok(avd)
}

// ---- quick boot marker ----

fn stamps(dir: &Path) -> Option<serde_json::Value> {
    let time = |rel: &str| {
        let modified = std::fs::metadata(dir.join(rel)).and_then(|m| m.modified()).ok()?;
        u64::try_from(modified.duration_since(UNIX_EPOCH).ok()?.as_nanos()).ok()
    };
    Some(serde_json::json!({
        "snapshot": time("snapshots/default_boot/snapshot.pb")?,
        "disk": time("userdata-qemu.img.qcow2")?,
        "config": time("config.ini")?,
    }))
}

pub fn quick_boot_ready(dir: &Path) -> bool {
    let saved = std::fs::read(dir.join(MARKER))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    saved.is_some() && saved == stamps(dir)
}

/// Records that snapshot, disk and config belong together right now.
pub(super) fn write_marker(dir: &Path) -> Result<()> {
    if let Some(stamps) = stamps(dir) {
        std::fs::write(dir.join(MARKER), stamps.to_string())?;
    }
    Ok(())
}

fn remove_marker(dir: &Path) -> Result<()> {
    match std::fs::remove_file(dir.join(MARKER)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Stale locks make the emulator refuse to start. Only safe with no process.
fn remove_stale_locks(env: &Env, name: &str, dir: &Path) {
    if process::exists(env, name) {
        return;
    }
    for path in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()) {
        if path.extension().is_some_and(|e| e == "lock") {
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
        }
    }
}

// ---- stop ----

fn wait_gone(env: &Env, name: &str, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while process::exists(env, name) {
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    true
}

fn kill_and_wait(env: &Env, name: &str) -> Result<()> {
    process::kill(env, name);
    if wait_gone(env, name, 15) {
        Ok(())
    } else {
        Err(Error::failed(format!("could not end the emulator process of '{name}'")))
    }
}

/// Fails unless no process of this AVD is left.
pub(super) fn ensure_gone(env: &Env, name: &str) -> Result<()> {
    if process::exists(env, name) {
        kill_and_wait(env, name)?;
    }
    Ok(())
}

/// Ends an emulator that is not worth saving. It gets the chance to close its
/// disks first; a hard kill only follows when it does not go.
fn end_emulator(env: &Env, name: &str, serial: Option<&str>) -> Result<()> {
    if let Some(serial) = serial.filter(|_| process::exists(env, name)) {
        let _ = adb(env, serial, &["emu", "kill"], 10);
        if wait_gone(env, name, 10) {
            return Ok(());
        }
    }
    kill_and_wait(env, name)
}

/// The emulator console ends every reply with `OK` or `KO: reason`.
pub(super) fn console_ok(reply: &str) -> bool {
    reply.lines().last().is_some_and(|l| l.trim() == "OK")
}

pub(super) fn stop_locked(env: &Env, name: &str, dir: &Path, save: bool, log: Log) -> Result<()> {
    let Some(p) = process::find(env, name) else {
        log(&format!("'{name}' is not running"));
        remove_stale_locks(env, name, dir);
        return Ok(());
    };
    remove_marker(dir)?;
    let mut saved = false;
    if let Some(serial) = p.serial() {
        // Only a healthy guest is saved: a snapshot of a hung or booting one
        // would be loaded by the next quick boot.
        if healthy(env, &p) {
            let _ = adb(env, &serial, &["shell", "sync"], 20);
            if save {
                log("saving the quick boot snapshot");
                let reply = adb(env, &serial, &["emu", "avd", "snapshot", "save", "default_boot"], 120);
                saved = matches!(&reply, Ok(o) if console_ok(o));
                if !saved {
                    log(&format!("snapshot not saved, the next boot will be cold: {reply:?}"));
                }
            }
        }
        log("stopping");
        let _ = adb(env, &serial, &["emu", "kill"], 10);
    }
    if !wait_gone(env, name, 30) {
        log("the emulator did not exit, ending its process");
        saved = false;
        kill_and_wait(env, name)?;
    }
    remove_stale_locks(env, name, dir);
    if saved {
        write_marker(dir)?;
    }
    Ok(())
}

/// `save` keeps a snapshot so the next start can quick boot.
pub fn stop(env: &Env, name: &str, save: bool, log: Log) -> Result<()> {
    let avd = find_avd(env, name)?;
    let dir = PathBuf::from(&avd.path);
    let _lock = lock_avd(&dir, log)?;
    find_avd(env, name)?;
    stop_locked(env, name, &dir, save, log)
}

// ---- start ----

fn port_free(port: u16) -> bool {
    [port, port + 1].iter().all(|p| TcpListener::bind(("127.0.0.1", *p)).is_ok())
}

/// `wanted` must be free; `previous` is reused when it still is, so a restarted
/// emulator keeps its serial.
fn choose_port(wanted: Option<u16>, previous: Option<u16>) -> Result<u16> {
    let taken = process::claimed_ports();
    let free = |port: &u16| !taken.contains(port) && port_free(*port);
    match wanted {
        Some(port) => {
            // A holder that is not an emulator may be gone in a moment.
            let end = Instant::now() + Duration::from_secs(10);
            while !free(&port) {
                if taken.contains(&port) || Instant::now() > end {
                    return Err(Error::failed(format!("port {port} or {} is in use", port + 1)));
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Ok(port)
        }
        None => previous
            .into_iter()
            .chain((FIRST_PORT..=LAST_PORT).step_by(2))
            .find(free)
            .ok_or_else(|| Error::failed("no free emulator port")),
    }
}

#[derive(Debug, PartialEq)]
struct Attempt {
    cold: bool,
    gpu: String,
}

/// The launches `start` may make, in order: one first launch, then at most two
/// cold recovery launches. A hung emulator has already had its first launch.
/// `default_gpu` means nobody chose the GPU mode, so `auto` may be tried.
fn attempts(quick: bool, hung: bool, gpu: &str, default_gpu: bool) -> Vec<Attempt> {
    let attempt = |cold, gpu: &str| Attempt { cold, gpu: gpu.to_string() };
    let first = (!hung).then(|| attempt(!quick, gpu));
    let recovery = [attempt(true, gpu), attempt(true, if default_gpu { "auto" } else { gpu })];
    first.into_iter().chain(recovery).collect()
}

/// Always headless: the screen is only ever shown through scrcpy.
fn launch_args(name: &str, port: u16, attempt: &Attempt, snapshot: Option<&str>) -> Vec<String> {
    let port = port.to_string();
    let mut args = vec!["-avd", name, "-port", &port, "-no-window", "-no-audio"];
    args.extend(["-no-boot-anim", "-no-snapshot-save", "-gpu", &attempt.gpu]);
    if let Some(snapshot) = snapshot {
        args.extend(["-snapshot", snapshot]);
    } else if attempt.cold {
        args.push("-no-snapshot-load");
    }
    args.into_iter().map(String::from).collect()
}

struct Launch<'a> {
    env: &'a Env,
    name: &'a str,
    port: Option<u16>,
    previous_port: Option<u16>,
    output: &'a File,
    dir: &'a Path,
    /// Load this named snapshot instead of the quick boot one.
    snapshot: Option<&'a str>,
}

impl Launch<'_> {
    /// Holds the machine-wide port lock until the emulator has bound its port.
    fn spawn(&self, attempt: &Attempt, log: Log) -> Result<(Child, u16)> {
        let emulator = self
            .env
            .emulator()
            .ok_or_else(|| Error::failed("the Android emulator is not installed (see `doctor`)"))?;
        let _ports = lock("ports.lock", log)?;
        let port = choose_port(self.port, self.previous_port)?;
        let mut cmd = process::command(&emulator);
        cmd.args(launch_args(self.name, port, attempt, self.snapshot));
        cmd.env("ANDROID_AVD_HOME", &self.env.avd_home);
        if let Some(sdk) = &self.env.sdk {
            cmd.env("ANDROID_SDK_ROOT", sdk).env("ANDROID_HOME", sdk);
        }
        cmd.stdin(Stdio::null())
            .stdout(self.output.try_clone()?)
            .stderr(self.output.try_clone()?);
        // Only now can the disk change; a launch that never happens keeps Quick Boot.
        remove_marker(self.dir)?;
        let mut child = spawn_detached(&mut cmd)?;
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end
            && child.try_wait()?.is_none()
            && TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err()
        {
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok((child, port))
    }
}

/// The emulator must outlive its caller: own process group, out of its job.
pub(super) fn spawn_detached(cmd: &mut std::process::Command) -> std::io::Result<Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        const NEW_GROUP: u32 = 0x0000_0200;
        const BREAKAWAY: u32 = 0x0100_0000;
        // Breaking away is denied by some jobs; then start inside the job.
        cmd.creation_flags(NO_WINDOW | NEW_GROUP | BREAKAWAY)
            .spawn()
            .or_else(|_| cmd.creation_flags(NO_WINDOW | NEW_GROUP).spawn())
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0).spawn()
    }
}

fn flooded(log_file: &Path) -> bool {
    std::fs::metadata(log_file).is_ok_and(|m| m.len() > LOG_LIMIT)
}

/// A quick boot answers in seconds. Sometimes the adb transport of a restored
/// guest stays offline for good, so it is not worth the whole timeout.
fn stuck_offline(cold: bool, elapsed: Duration, error: &str) -> bool {
    !cold && elapsed > Duration::from_secs(20) && error.contains("device offline")
}

/// `None` once the guest is healthy, otherwise why the launch failed.
fn wait_boot(
    env: &Env,
    name: &str,
    child: &mut Child,
    port: u16,
    log_file: &Path,
    cold: bool,
    timeout: Duration,
) -> Result<Option<String>> {
    let started = Instant::now();
    let end = started + timeout;
    let serial = process::serial(port);
    let mut last = String::new();
    while Instant::now() < end {
        if flooded(log_file) {
            return Ok(Some("the emulator flooded its log".into()));
        }
        if child.try_wait()?.is_some() && !process::exists(env, name) {
            return Ok(Some("the emulator process exited".into()));
        }
        match probe(env, &serial) {
            Ok(()) => return Ok(None),
            Err(e) if stuck_offline(cold, started.elapsed(), &e) => {
                return Ok(Some("the restored guest stayed offline".into()));
            }
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Ok(Some(format!("not healthy after {} s ({last})", timeout.as_secs())))
}

/// Runs the plan until a launch boots. A launch that errors counts as a failed
/// one, and `end` clears away what each failure left. When every launch failed
/// and the last one errored, that error is returned.
fn run_plan<T>(
    plan: &[Attempt],
    mut launch: impl FnMut(usize, &Attempt) -> Result<Option<T>>,
    mut end: impl FnMut(usize, Option<&Error>) -> Result<()>,
) -> Result<Option<(usize, T)>> {
    let mut error = None;
    for (i, attempt) in plan.iter().enumerate() {
        match launch(i, attempt) {
            Ok(Some(booted)) => return Ok(Some((i, booted))),
            Ok(None) => error = None,
            Err(e) => error = Some(e),
        }
        end(i, error.as_ref())?;
    }
    error.map_or(Ok(None), Err)
}

/// Gives an emulator that is already there the chance to finish booting.
fn settle(env: &Env, name: &str, dir: &Path, timeout: Duration, log: Log) -> Option<(EmuProcess, bool)> {
    let end = Instant::now() + timeout;
    let mut retried = false;
    loop {
        let p = process::find(env, name)?;
        if healthy(env, &p) {
            return Some((p, true));
        }
        if Instant::now() < end && age_secs(&p) < BOOT_GRACE_SECS && !has_booted(dir, &p) {
            log("already starting, waiting for it to boot");
            std::thread::sleep(Duration::from_secs(3));
        } else if !retried {
            retried = true;
            std::thread::sleep(Duration::from_secs(5));
        } else {
            return Some((p, false));
        }
    }
}

fn set_reverse(env: &Env, serial: &str, ports: &[u16]) -> Result<()> {
    for port in ports {
        let spec = format!("tcp:{port}");
        adb(env, serial, &["reverse", &spec, &spec], 10)?;
    }
    Ok(())
}

fn refuse_other_devices(env: &Env, name: &str) -> Result<()> {
    let own = process::find(env, name).and_then(|p| p.serial());
    let others: Vec<String> = process::devices(env)?
        .into_iter()
        .map(|d| d.0)
        .filter(|s| Some(s) != own.as_ref())
        .collect();
    if others.is_empty() {
        return Ok(());
    }
    Err(Error::new(
        ErrorKind::Refused,
        format!("--exclusive: other adb devices are attached: {}", others.join(", ")),
    ))
}

fn finish(env: &Env, name: &str, started: Instant, boot: Option<&'static str>, recovered: bool) -> Result<StartResult> {
    Ok(StartResult {
        avd: status(env, name)?,
        already_running: boot.is_none(),
        boot,
        recovered,
        seconds: (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    })
}

/// A rejected snapshot makes the emulator cold boot by itself, and its log is
/// buffered while it runs, so ask its console what it loaded.
fn loaded_snapshot(env: &Env, port: u16, snapshot: &str) -> bool {
    adb(env, &process::serial(port), &["emu", "avd", "snapshot", "get"], 15)
        .is_ok_and(|reply| console_names(&reply, snapshot))
}

fn console_names(reply: &str, snapshot: &str) -> bool {
    console_ok(reply) && reply.lines().any(|l| l.trim() == snapshot)
}

fn log_since(path: &Path, offset: u64) -> String {
    let mut bytes = Vec::new();
    if let Ok(mut file) = File::open(path) {
        let _ = file.seek(SeekFrom::Start(offset));
        let _ = file.read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(super) fn start_locked(
    env: &Env,
    avd: &Avd,
    options: &StartOptions,
    mut previous_port: Option<u16>,
    log: Log,
) -> Result<StartResult> {
    let started = Instant::now();
    let name = avd.name.as_str();
    let dir = PathBuf::from(&avd.path);
    if options.exclusive {
        refuse_other_devices(env, name)?;
    }

    let mut hung = false;
    if let Some((p, ok)) = settle(env, name, &dir, options.timeout, log) {
        previous_port = p.port;
        if !ok {
            log("unhealthy (offline or hung): recovering");
            remove_marker(&dir)?;
            end_emulator(env, name, p.serial().as_deref())?;
            hung = true;
        } else {
            // Returned as it is, window or not: a run is never interrupted.
            set_reverse(env, &p.serial().unwrap_or_default(), &options.reverse)?;
            return finish(env, name, started, None, false);
        }
    }

    if !avd.image_installed {
        return Err(Error::failed(format!("the system image of '{name}' is not installed")));
    }
    if env.emulator().is_none() {
        return Err(Error::failed("the Android emulator is not installed (see `doctor`)"));
    }
    let config_gpu = avd.config.gpu.clone().filter(|g| g != "auto");
    let default_gpu = options.gpu.is_none() && config_gpu.is_none();
    // swiftshader crashes on some hosts, so the default is the host GPU.
    let gpu = options.gpu.clone().or(config_gpu).unwrap_or_else(|| "host".into());

    remove_stale_locks(env, name, &dir);
    let quick = !options.cold && quick_boot_ready(&dir);
    let plan = attempts(quick, hung, &gpu, default_gpu);

    work_dir()?;
    let log_file = log_path(&dir, name);
    // The previous start's log is the evidence when something failed there.
    let _ = std::fs::rename(&log_file, log_file.with_extension("log.prev"));
    File::create(&log_file)?;
    let output = OpenOptions::new().append(true).open(&log_file)?;
    let launch = Launch { env, name, port: options.port, previous_port, output: &output, dir: &dir, snapshot: None };
    // The console port of the launch in progress, so it can be asked to exit.
    let port = Cell::new(None);
    let failure = RefCell::new(String::new());
    let booted = run_plan(
        &plan,
        |_, attempt| {
            log(&format!(
                "{} boot of '{name}' (headless, gpu {})",
                if attempt.cold { "cold" } else { "quick" },
                attempt.gpu
            ));
            let timeout = if attempt.cold {
                options.timeout
            } else {
                options.timeout.min(Duration::from_secs(60))
            };
            port.set(None);
            let (mut child, chosen) = launch.spawn(attempt, log)?;
            port.set(Some(chosen));
            if let Some(reason) = wait_boot(env, name, &mut child, chosen, &log_file, attempt.cold, timeout)? {
                failure.replace(reason);
                return Ok(None);
            }
            let loaded = !attempt.cold && loaded_snapshot(env, chosen, "default_boot");
            Ok(Some((chosen, if loaded { "quick" } else { "cold" })))
        },
        |i, error| {
            let reason = error.map_or_else(|| failure.take(), |e| e.to_string());
            let line = format!("launch {} of {} failed: {reason}", i + 1, plan.len());
            log(&line);
            end_emulator(env, name, port.get().map(process::serial).as_deref())?;
            remove_stale_locks(env, name, &dir);
            if flooded(&log_file) {
                File::create(&log_file)?;
            }
            writeln!(&output, "scrcpy-emu: {line}")?;
            Ok(())
        },
    )?;
    let Some((i, (port, kind))) = booted else {
        return Err(Error::new(
            ErrorKind::Unhealthy,
            format!("'{name}' did not boot after {} launches; log: {}", plan.len(), log_file.display()),
        ));
    };
    // The emulator prints no such line after a quick boot.
    writeln!(&output, "scrcpy-emu: {BOOTED}")?;
    set_reverse(env, &process::serial(port), &options.reverse)?;
    finish(env, name, started, Some(kind), hung || i > 0)
}

/// Boots a stopped AVD from a named snapshot. Only the emulator's own word
/// that it loaded counts; a silent cold boot is a failure. Call under the lock.
pub(super) fn start_snapshot(
    env: &Env,
    avd: &Avd,
    snapshot: &str,
    previous_port: Option<u16>,
    log: Log,
) -> Result<()> {
    let name = avd.name.as_str();
    let dir = PathBuf::from(&avd.path);
    remove_stale_locks(env, name, &dir);
    work_dir()?;
    let log_file = log_path(&dir, name);
    let _ = std::fs::rename(&log_file, log_file.with_extension("log.prev"));
    File::create(&log_file)?;
    let output = OpenOptions::new().append(true).open(&log_file)?;
    let launch = Launch {
        env,
        name,
        port: None,
        previous_port,
        output: &output,
        dir: &dir,
        snapshot: Some(snapshot),
    };
    let config_gpu = avd.config.gpu.clone().filter(|g| g != "auto");
    let attempt = Attempt { cold: false, gpu: config_gpu.unwrap_or_else(|| "host".into()) };
    let mut reason = String::new();
    // Twice: a restored guest sometimes stays offline.
    for _ in 0..2 {
        log(&format!("starting '{name}' from snapshot '{snapshot}'"));
        let offset = output.metadata()?.len();
        let (mut child, port) = launch.spawn(&attempt, log)?;
        let failed = wait_boot(env, name, &mut child, port, &log_file, false, Duration::from_secs(90))?;
        let loaded = failed.is_none() && loaded_snapshot(env, port, snapshot);
        match failed {
            None if loaded => {
                writeln!(&output, "scrcpy-emu: {BOOTED}")?;
                return Ok(());
            }
            None => reason = "the emulator did not load the snapshot".into(),
            Some(e) => reason = e,
        }
        end_emulator(env, name, Some(&process::serial(port)))?;
        remove_stale_locks(env, name, &dir);
        // The log is complete only now that the emulator has ended.
        if log_since(&log_file, offset).contains("Failed to load snapshot") {
            reason = "the emulator could not load the snapshot".into();
            break;
        }
    }
    Err(Error::failed(format!("snapshot '{snapshot}' was not restored: {reason}; log: {}", log_file.display())))
}

fn check(options: &StartOptions) -> Result<()> {
    match options.port {
        Some(p) if p % 2 != 0 || !(FIRST_PORT..=LAST_PORT).contains(&p) => Err(Error::usage(format!(
            "--port must be even and between {FIRST_PORT} and {LAST_PORT}"
        ))),
        _ => Ok(()),
    }
}

/// Idempotent: returns at once when healthy, waits when booting, recovers when hung.
pub fn start(env: &Env, name: &str, options: &StartOptions, log: Log) -> Result<StartResult> {
    check(options)?;
    let avd = find_avd(env, name)?;
    let _lock = lock_avd(Path::new(&avd.path), log)?;
    // It may have been edited or removed while this waited.
    start_locked(env, &find_avd(env, name)?, options, None, log)
}

pub fn restart(env: &Env, name: &str, options: &StartOptions, log: Log) -> Result<StartResult> {
    check(options)?;
    let avd = find_avd(env, name)?;
    let dir = PathBuf::from(&avd.path);
    let _lock = lock_avd(&dir, log)?;
    let avd = find_avd(env, name)?;
    let previous_port = process::find(env, name).and_then(|p| p.port);
    stop_locked(env, name, &dir, true, log)?;
    start_locked(env, &avd, options, previous_port, log)
}

pub(super) fn healthy_serial(env: &Env, name: &str) -> Result<String> {
    process::find(env, name)
        .and_then(|p| p.serial())
        .filter(|s| is_healthy(env, s))
        .ok_or_else(|| Error::new(ErrorKind::Unhealthy, format!("'{name}' is not running: start it first")))
}

// ---- optimize ----

pub(super) const ORIGINALS: &str = "scrcpy-emu-optimize.json";

const SETTINGS: [(&str, &str, &str); 6] = [
    // namespace, key, optimized value
    ("global", "window_animation_scale", "0"),
    ("global", "transition_animation_scale", "0"),
    ("global", "animator_duration_scale", "0"),
    ("global", "stay_on_while_plugged_in", "7"),
    ("system", "screen_off_timeout", "2147483647"),
    ("system", "accelerometer_rotation", "0"),
];

/// What the guest looked like before `optimize on` touched it.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Originals {
    /// `namespace/key` to value; `None` means the setting was unset.
    settings: BTreeMap<String, Option<String>>,
    /// Package to "was enabled", only for packages this tool switched.
    packages: BTreeMap<String, bool>,
}

fn load_originals(path: &Path) -> Result<Option<Originals>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| Error::failed(format!("{} is damaged: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Written beside the target and renamed, so a crash never leaves half a file.
fn save_originals(path: &Path, originals: &Originals) -> Result<()> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, serde_json::to_vec_pretty(originals).map_err(|e| Error::failed(e.to_string()))?)?;
    std::fs::rename(temp, path)?;
    Ok(())
}

fn check_package(package: &str) -> Result<()> {
    if !package.is_empty() && package.bytes().all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b)) {
        Ok(())
    } else {
        Err(Error::usage(format!("invalid package name '{package}'")))
    }
}

struct Guest<'a> {
    env: &'a Env,
    serial: String,
}

impl Guest<'_> {
    fn shell(&self, args: &[&str]) -> Result<String> {
        adb(self.env, &self.serial, &[&["shell"], args].concat(), 30)
    }

    fn get(&self, namespace: &str, key: &str) -> Result<Option<String>> {
        let value = self.shell(&["settings", "get", namespace, key])?;
        Ok((value != "null").then_some(value))
    }

    fn put(&self, namespace: &str, key: &str, value: Option<&str>) -> Result<()> {
        match value {
            // The device shell re-splits arguments, so the value is quoted.
            Some(v) => self.shell(&["settings", "put", namespace, key, &quote(v)])?,
            None => self.shell(&["settings", "delete", namespace, key])?,
        };
        Ok(())
    }

    fn enabled(&self, package: &str) -> Result<bool> {
        let line = format!("package:{package}");
        let listed = |flag: &str| -> Result<bool> {
            let out = self.shell(&["pm", "list", "packages", flag])?;
            Ok(out.lines().any(|l| l.trim() == line))
        };
        if listed("-e")? {
            Ok(true)
        } else if listed("-d")? {
            Ok(false)
        } else {
            Err(Error::failed("not installed"))
        }
    }

    fn set_enabled(&self, package: &str, enabled: bool) -> Result<()> {
        if enabled {
            self.shell(&["pm", "enable", package])?;
        } else {
            self.shell(&["pm", "disable-user", "--user", "0", package])?;
        }
        if self.enabled(package)? == enabled {
            Ok(())
        } else {
            Err(Error::failed("the device refused the change"))
        }
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

fn optimize_on(guest: &Guest, path: &Path, disable: &[String], enable: &[String], log: Log) -> Result<()> {
    let mut originals = load_originals(path)?.unwrap_or_default();
    // Every original is on disk before the first change.
    for (namespace, key, _) in SETTINGS {
        let id = format!("{namespace}/{key}");
        if let Entry::Vacant(slot) = originals.settings.entry(id) {
            slot.insert(guest.get(namespace, key)?);
        }
    }
    save_originals(path, &originals)?;
    for (namespace, key, value) in SETTINGS {
        guest.put(namespace, key, Some(value))?;
    }
    let mut failed = Vec::new();
    let packages = disable.iter().map(|p| (p, false)).chain(enable.iter().map(|p| (p, true)));
    for (package, wanted) in packages {
        let changed = switch_package(
            &mut originals,
            path,
            package,
            wanted,
            || guest.enabled(package),
            || guest.set_enabled(package, wanted),
        );
        match changed {
            Ok(true) => log(&format!("{} {package}", if wanted { "enabled" } else { "disabled" })),
            Ok(false) => {}
            Err(e) => failed.push(format!("{package}: {e}")),
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Error::failed(format!("refused or missing: {}", failed.join("; "))))
    }
}

/// Switches one package, with its original state on disk before the change.
/// Returns whether it changed.
fn switch_package(
    originals: &mut Originals,
    path: &Path,
    package: &str,
    wanted: bool,
    enabled: impl Fn() -> Result<bool>,
    set: impl Fn() -> Result<()>,
) -> Result<bool> {
    let was = enabled()?;
    if was == wanted {
        return Ok(false);
    }
    let new = !originals.packages.contains_key(package);
    originals.packages.entry(package.to_string()).or_insert(was);
    save_originals(path, originals)?;
    if let Err(e) = set() {
        // Dropped only when the package is known to be as it was.
        if new && enabled().is_ok_and(|now| now == was) {
            originals.packages.remove(package);
            save_originals(path, originals)?;
        }
        return Err(e);
    }
    Ok(true)
}

/// Restores every recorded value and reads it back; the record stays unless all
/// of them succeeded.
fn optimize_off(guest: &Guest, path: &Path, originals: &Originals) -> Result<()> {
    let mut failed = Vec::new();
    for (id, value) in &originals.settings {
        let (namespace, key) = id.split_once('/').unwrap_or(("", id));
        let restore = || -> Result<()> {
            guest.put(namespace, key, value.as_deref())?;
            if guest.get(namespace, key)? == *value {
                Ok(())
            } else {
                Err(Error::failed("read back a different value"))
            }
        };
        if let Err(e) = restore() {
            failed.push(format!("{id}: {e}"));
        }
    }
    for (package, was_enabled) in &originals.packages {
        if let Err(e) = check_package(package).and_then(|_| guest.set_enabled(package, *was_enabled)) {
            failed.push(format!("{package}: {e}"));
        }
    }
    if !failed.is_empty() {
        return Err(Error::failed(format!("not restored: {}", failed.join("; "))));
    }
    std::fs::remove_file(path)?;
    Ok(())
}

/// Test-friendly settings, exactly reversible. Packages are only touched when
/// the caller names them.
pub fn optimize(env: &Env, name: &str, on: bool, disable: &[String], enable: &[String], log: Log) -> Result<()> {
    disable.iter().chain(enable).try_for_each(|p| check_package(p))?;
    if !on && !(disable.is_empty() && enable.is_empty()) {
        return Err(Error::usage("'off' restores what 'on' recorded and takes no package lists"));
    }
    let avd = find_avd(env, name)?;
    let _lock = lock_avd(Path::new(&avd.path), log)?;
    let path = Path::new(&avd.path).join(ORIGINALS);
    let originals = load_originals(&path)?;
    if !on && originals.is_none() {
        log("nothing to restore");
        return Ok(());
    }
    let serial = healthy_serial(env, name)?;
    let guest = Guest { env, serial };
    match originals {
        Some(originals) if !on => optimize_off(&guest, &path, &originals),
        _ => optimize_on(&guest, &path, disable, enable, log),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulator::testutil::temp_dir;

    fn kinds(plan: &[Attempt]) -> Vec<(bool, &str)> {
        plan.iter().map(|a| (a.cold, a.gpu.as_str())).collect()
    }

    #[test]
    fn one_launch_then_at_most_two_recoveries() {
        assert_eq!(kinds(&attempts(true, false, "host", true)), [(false, "host"), (true, "host"), (true, "auto")]);
        assert_eq!(kinds(&attempts(false, false, "host", true)), [(true, "host"), (true, "host"), (true, "auto")]);
        assert_eq!(kinds(&attempts(false, false, "off", false)), [(true, "off"), (true, "off"), (true, "off")]);
        assert_eq!(kinds(&attempts(true, true, "host", true)), [(true, "host"), (true, "auto")]);
    }

    #[test]
    fn a_launch_that_errors_still_leaves_the_recoveries() {
        let plan = attempts(true, false, "host", true);
        let mut ended = Vec::new();
        let booted = run_plan(
            &plan,
            |i, a| if i == 0 { Err(Error::failed("port in use")) } else { Ok(Some(a.cold)) },
            |i, e| {
                ended.push((i, e.map(ToString::to_string)));
                Ok(())
            },
        );
        assert_eq!(booted.unwrap(), Some((1, true)));
        assert_eq!(ended, [(0, Some("port in use".to_string()))]);
        let mut launches = 0;
        let failed = run_plan::<()>(&plan, |_, _| { launches += 1; Err(Error::failed("no")) }, |_, _| Ok(()));
        assert_eq!((launches, failed.unwrap_err().kind), (3, ErrorKind::Failed));
        assert_eq!(run_plan::<()>(&plan, |_, _| Ok(None), |_, _| Ok(())).unwrap(), None);
    }

    #[test]
    fn a_log_over_the_limit_is_a_flood() {
        let dir = temp_dir("flood");
        let file = File::create(dir.join("a.log")).unwrap();
        file.set_len(LOG_LIMIT).unwrap();
        assert!(!flooded(&dir.join("a.log")));
        file.set_len(LOG_LIMIT + 1).unwrap();
        assert!(flooded(&dir.join("a.log")));
        drop(file);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_package_is_recorded_before_it_is_switched() {
        let dir = temp_dir("packages");
        let path = dir.join(ORIGINALS);
        let recorded = || load_originals(&path).unwrap().is_some_and(|o| o.packages.contains_key("p"));
        let mut originals = Originals::default();
        // The change fails and nothing changed: no entry stays.
        let r = switch_package(&mut originals, &path, "p", false, || Ok(true), || {
            assert!(recorded(), "recorded before the change");
            Err(Error::failed("refused"))
        });
        assert!(r.is_err() && !recorded());
        // The change fails and the state cannot be read back: the entry stays.
        let asked = Cell::new(false);
        let r = switch_package(
            &mut originals,
            &path,
            "p",
            false,
            || if asked.replace(true) { Err(Error::failed("offline")) } else { Ok(true) },
            || Err(Error::failed("offline")),
        );
        assert!(r.is_err() && recorded());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_long_offline_quick_boot_is_given_up_early() {
        let offline = "adb get-state failed: error: device offline";
        assert!(stuck_offline(false, Duration::from_secs(21), offline));
        assert!(!stuck_offline(false, Duration::from_secs(10), offline));
        assert!(!stuck_offline(true, Duration::from_secs(90), offline));
        assert!(!stuck_offline(false, Duration::from_secs(30), "sys.boot_completed: ''"));
    }

    #[test]
    fn every_launch_is_headless() {
        for (cold, snapshot) in [(false, None), (true, None), (false, Some("s1"))] {
            let attempt = Attempt { cold, gpu: "host".into() };
            let args = launch_args("a", 5580, &attempt, snapshot);
            assert!(args.contains(&"-no-window".into()) && args.contains(&"-no-audio".into()), "{args:?}");
            assert_eq!(args.contains(&"-no-snapshot-load".into()), cold);
            assert_eq!(args.contains(&"-snapshot".into()), snapshot.is_some());
        }
    }

    #[test]
    fn a_rejected_snapshot_is_a_cold_boot() {
        assert!(console_names("default_boot\r\r\nOK\r\r\n", "default_boot"));
        assert!(!console_names("(null)\r\r\nOK\r\r\n", "default_boot"));
        assert!(!console_names("one_more\r\nOK", "one"));
    }

    fn touch(path: &Path, secs: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
    }

    fn marked(tag: &str) -> PathBuf {
        let dir = temp_dir(tag);
        touch(&dir.join("snapshots/default_boot/snapshot.pb"), 1000);
        touch(&dir.join("userdata-qemu.img.qcow2"), 1000);
        touch(&dir.join("config.ini"), 1000);
        std::fs::write(dir.join(MARKER), stamps(&dir).unwrap().to_string()).unwrap();
        dir
    }

    #[test]
    fn quick_boot_only_when_nothing_changed() {
        let dir = marked("match");
        assert!(quick_boot_ready(&dir));
        for changed in ["userdata-qemu.img.qcow2", "config.ini", "snapshots/default_boot/snapshot.pb"] {
            touch(&dir.join(changed), 2000);
            assert!(!quick_boot_ready(&dir), "{changed}");
            touch(&dir.join(changed), 1000);
        }
        assert!(quick_boot_ready(&dir));
        std::fs::remove_file(dir.join(MARKER)).unwrap();
        assert!(!quick_boot_ready(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_disk_is_never_eligible() {
        let dir = marked("nodisk");
        std::fs::remove_file(dir.join("userdata-qemu.img.qcow2")).unwrap();
        assert!(!quick_boot_ready(&dir));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn originals_round_trip_and_keep_unset() {
        let dir = temp_dir("originals");
        let path = dir.join(ORIGINALS);
        assert_eq!(load_originals(&path).unwrap(), None);
        let mut originals = Originals::default();
        originals.settings.insert("global/a".into(), None);
        originals.settings.insert("system/b".into(), Some("1.0".into()));
        originals.packages.insert("com.x".into(), true);
        save_originals(&path, &originals).unwrap();
        assert_eq!(load_originals(&path).unwrap(), Some(originals));
        std::fs::write(&path, "{").unwrap();
        assert!(load_originals(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lock_is_exclusive_and_inputs_are_checked() {
        let held = lock("unit-test.lock", &|_| {}).unwrap();
        let other = File::create(work_dir().unwrap().join("unit-test.lock")).unwrap();
        assert!(other.try_lock().is_err());
        drop(held);
        assert!(other.try_lock().is_ok());
        assert!(check(&StartOptions { port: Some(5581), ..Default::default() }).is_err());
        assert!(check(&StartOptions { port: Some(5580), ..Default::default() }).is_ok());
        assert!(check_package("com.a_b.c").is_ok());
        assert!(check_package("a;reboot").is_err());
        assert_eq!(quote("a'b c"), r"'a'\''b c'");
        assert!(console_ok("OK"));
        assert!(!console_ok("KO: no"));
    }
}
