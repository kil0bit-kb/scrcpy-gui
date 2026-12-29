//! Command line front end of the emulator manager, for scripts and AI agents.
//! It works without ScrcpyGUI running.

use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use scrcpy_gui_v3_lib::emulator::{
    self, avd, backup, images, lifecycle, runtime, sdk::Env, screen, snapshot, AvdState, Config, Error,
    ErrorKind, Result,
};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Parser)]
#[command(name = "scrcpy-emu", version, about = "Manage Android emulators")]
struct Cli {
    /// Print exactly one JSON object on stdout
    #[arg(long, global = true)]
    json: bool,
    /// Android SDK folder (default: detected)
    #[arg(long, global = true, value_name = "PATH")]
    sdk: Option<PathBuf>,
    /// AVD folder (default: detected)
    #[arg(long, global = true, value_name = "PATH")]
    avd_home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List virtual devices and their state
    List,
    /// List installed system images
    Images {
        /// Everything the SDK repository offers
        #[arg(long)]
        available: bool,
    },
    /// Show what was detected and what is wrong
    Doctor,
    /// Exit 0 when the emulator is healthy, 3 otherwise
    Status { name: String },
    /// Start, or recover, an emulator and wait until it has booted
    #[command(alias = "ensure")]
    Start {
        name: String,
        #[command(flatten)]
        flags: StartFlags,
    },
    /// Show and control a running emulator through scrcpy
    Screen { name: String },
    /// Stop an emulator, keeping a quick boot snapshot
    Stop {
        name: String,
        /// Do not save a snapshot; the next boot is cold
        #[arg(long)]
        no_save: bool,
    },
    /// Stop and start again
    Restart {
        name: String,
        #[command(flatten)]
        flags: StartFlags,
    },
    /// Apply settings suited to automated testing, or restore the originals
    Optimize {
        name: String,
        state: Toggle,
        /// Packages to disable (only with `on`)
        #[arg(long, value_delimiter = ',', value_name = "PACKAGES")]
        disable_packages: Vec<String>,
        /// Packages to enable (only with `on`)
        #[arg(long, value_delimiter = ',', value_name = "PACKAGES")]
        enable_packages: Vec<String>,
    },
    /// Create a virtual device
    Create {
        name: String,
        /// system-images;<api>;<tag>;<abi>
        #[arg(long, value_name = "PKG")]
        image: String,
        #[command(flatten)]
        hardware: Hardware,
    },
    /// Rename a stopped virtual device
    Rename { old: String, new: String },
    /// Copy a stopped virtual device, data and snapshots included
    Clone { source: String, new: String },
    /// Delete a virtual device (a backup is kept)
    Delete {
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// Change settings of a stopped virtual device
    Edit {
        name: String,
        #[command(flatten)]
        hardware: Hardware,
        #[arg(long, value_name = "PKG")]
        image: Option<String>,
        /// Allow a change that erases the device's data
        #[arg(long)]
        yes: bool,
    },
    /// Factory reset (a backup is kept)
    Wipe {
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// List, save, restore or delete snapshots
    #[command(subcommand)]
    Snapshot(SnapshotCommand),
    /// List, restore or delete backups
    #[command(subcommand)]
    Backup(BackupCommand),
    /// Install or uninstall system images
    #[command(subcommand)]
    Image(ImageCommand),
}

#[derive(Subcommand)]
enum SnapshotCommand {
    List { name: String },
    Save { name: String, snapshot: String },
    Restore {
        name: String,
        snapshot: String,
        #[arg(long)]
        yes: bool,
    },
    Delete {
        name: String,
        snapshot: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum BackupCommand {
    List { name: Option<String> },
    Restore {
        id: String,
        #[arg(long)]
        yes: bool,
    },
    Delete {
        id: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum ImageCommand {
    Install {
        package: String,
        /// Download it and accept its licence
        #[arg(long)]
        yes: bool,
    },
    Uninstall {
        package: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Args)]
struct Hardware {
    /// Memory in MB
    #[arg(long, value_name = "MB")]
    ram: Option<u64>,
    #[arg(long, value_name = "N")]
    cores: Option<u64>,
    #[arg(long, value_name = "WxH", value_parser = resolution)]
    resolution: Option<(u64, u64)>,
    #[arg(long, value_name = "DPI")]
    density: Option<u64>,
    /// Data partition in MB
    #[arg(long, value_name = "MB")]
    storage: Option<u64>,
    #[arg(long, value_name = "MODE")]
    gpu: Option<String>,
}

fn resolution(text: &str) -> std::result::Result<(u64, u64), String> {
    text.split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .ok_or_else(|| "expected WIDTHxHEIGHT, such as 1080x2400".into())
}

impl From<Hardware> for Config {
    fn from(h: Hardware) -> Self {
        Self {
            ram_mb: h.ram,
            cores: h.cores,
            width: h.resolution.map(|r| r.0),
            height: h.resolution.map(|r| r.1),
            density: h.density,
            storage_mb: h.storage,
            gpu: h.gpu,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Toggle {
    On,
    Off,
}

#[derive(Args)]
struct StartFlags {
    /// Emulators are always headless; accepted so older scripts keep working
    #[arg(long = "headless", hide = true)]
    _headless: bool,
    /// Skip the quick boot snapshot
    #[arg(long)]
    cold: bool,
    /// Even console port; adb uses the next one
    #[arg(long, value_name = "N")]
    port: Option<u16>,
    /// Emulator -gpu value (default: the AVD's setting, else host)
    #[arg(long, value_name = "MODE")]
    gpu: Option<String>,
    /// Ports to adb reverse into the guest
    #[arg(long, value_delimiter = ',', value_name = "PORTS")]
    reverse: Vec<u16>,
    /// Refuse while another adb device is attached
    #[arg(long)]
    exclusive: bool,
    /// Seconds to wait for each boot attempt
    #[arg(long, default_value_t = 180, value_name = "SECS")]
    timeout: u64,
}

impl From<StartFlags> for runtime::StartOptions {
    fn from(f: StartFlags) -> Self {
        Self {
            cold: f.cold,
            port: f.port,
            gpu: f.gpu,
            reverse: f.reverse,
            exclusive: f.exclusive,
            timeout: Duration::from_secs(f.timeout),
        }
    }
}

/// A caller's pipe must close when this program exits, so the emulator and the
/// adb server, which outlive it, must not inherit the standard handles.
#[cfg(windows)]
fn keep_std_handles_private() {
    use windows::Win32::Foundation::{SetHandleInformation, HANDLE_FLAGS, HANDLE_FLAG_INHERIT};
    use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // Failure only means there is no such handle.
        unsafe {
            if let Ok(handle) = GetStdHandle(id) {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
}

fn lower(value: impl std::fmt::Debug) -> String {
    format!("{value:?}").to_lowercase()
}

fn avd_line(a: &emulator::Avd) -> String {
    format!(
        "{}\t{}\t{}\tAndroid {}\t{}",
        a.name,
        lower(a.state),
        a.mode.map_or("-".into(), lower),
        a.android_version.as_deref().unwrap_or("?"),
        a.serial.as_deref().unwrap_or("-"),
    )
}

fn value(data: impl Serialize) -> Value {
    serde_json::to_value(data).unwrap_or_default()
}

fn started(result: emulator::StartResult) -> (Value, String) {
    let how = match result.boot {
        Some(boot) => format!("{boot} boot"),
        None => "already running".into(),
    };
    let line = format!("{}\t({how}, {} s)", avd_line(&result.avd), result.seconds);
    (value(&result), line)
}

/// Returns the JSON payload and the lines for people.
fn execute(command: Command, env: &Env) -> Result<(Value, String)> {
    let log = |line: &str| eprintln!("{line}");
    // Only commands that cannot destroy data accept a former name.
    let current = |name: String| -> Result<String> {
        let found = avd::resolve(env, &name)?;
        if found != name {
            eprintln!("{name} was renamed to {found}");
        }
        Ok(found)
    };
    Ok(match command {
        Command::List => {
            let avds = avd::list(env);
            let lines: Vec<String> = avds.iter().map(avd_line).collect();
            (value(&avds), lines.join("\n"))
        }
        Command::Images { available } => {
            let images = if available {
                images::available(env)?
            } else {
                emulator::overview(env).images
            };
            let lines: Vec<String> = images
                .iter()
                .map(|i| format!("{}\tAndroid {}", i.package, i.android_version.as_deref().unwrap_or("?")))
                .collect();
            (value(&images), lines.join("\n"))
        }
        Command::Doctor => {
            let problems = emulator::overview(env).problems;
            let Some(emulator) = env.emulator() else {
                return Err(Error::new(ErrorKind::Unhealthy, problems.join("; ")));
            };
            let sdk = env.sdk.as_ref().map(|p| p.display().to_string());
            let data = json!({
                "sdkPath": sdk,
                "avdHome": env.avd_home.display().to_string(),
                "adb": env.adb().display().to_string(),
                "emulator": emulator.display().to_string(),
                "problems": problems,
            });
            let lines = format!(
                "SDK: {}\nAVD home: {}\nadb: {}\n{}",
                sdk.as_deref().unwrap_or("not found"),
                env.avd_home.display(),
                env.adb().display(),
                if problems.is_empty() { "no problems".into() } else { problems.join("\n") },
            );
            (data, lines)
        }
        Command::Status { name } => {
            let name = current(name)?;
            let avd = runtime::status(env, &name)?;
            if avd.state != AvdState::Running {
                return Err(Error::new(ErrorKind::Unhealthy, format!("'{name}' is {}", lower(avd.state))));
            }
            (value(&avd), avd_line(&avd))
        }
        Command::Start { name, flags } => started(runtime::start(env, &current(name)?, &flags.into(), &log)?),
        Command::Restart { name, flags } => started(runtime::restart(env, &current(name)?, &flags.into(), &log)?),
        Command::Screen { name } => {
            let screen = screen::open(env, &current(name)?, &log)?;
            let how = if screen.already_open { "already open" } else { "opened" };
            let line = format!("{}\t{}\t{how} (scrcpy pid {})", screen.name, screen.serial, screen.pid);
            (value(&screen), line)
        }
        Command::Stop { name, no_save } => {
            let name = current(name)?;
            runtime::stop(env, &name, !no_save, &log)?;
            (Value::Null, format!("'{name}' is stopped"))
        }
        Command::Optimize { name, state, disable_packages, enable_packages } => {
            let name = current(name)?;
            let on = matches!(state, Toggle::On);
            runtime::optimize(env, &name, on, &disable_packages, &enable_packages, &log)?;
            (Value::Null, format!("'{name}' {}", if on { "optimized" } else { "restored" }))
        }
        Command::Create { name, image, hardware } => {
            let avd = lifecycle::create(env, &name, &image, &hardware.into(), &log)?;
            (value(&avd), avd_line(&avd))
        }
        Command::Rename { old, new } => {
            let avd = lifecycle::rename(env, &old, &new, &log)?;
            (value(&avd), avd_line(&avd))
        }
        Command::Clone { source, new } => {
            let avd = lifecycle::clone(env, &source, &new, &log)?;
            (value(&avd), avd_line(&avd))
        }
        Command::Delete { name, yes } => {
            let backup = lifecycle::delete(env, &name, yes, &log)?;
            (json!({ "backup": backup }), format!("'{name}' deleted; backup {backup}"))
        }
        Command::Edit { name, hardware, image, yes } => {
            lifecycle::edit(env, &name, &hardware.into(), image.as_deref(), yes, &log)?;
            (Value::Null, format!("'{name}' updated"))
        }
        Command::Wipe { name, yes } => {
            let backup = lifecycle::wipe(env, &name, yes, &log)?;
            (json!({ "backup": backup }), format!("'{name}' wiped; backup {backup}"))
        }
        Command::Snapshot(command) => match command {
            SnapshotCommand::List { name } => {
                let name = current(name)?;
                let snapshots = snapshot::list(env, &name)?;
                let lines: Vec<String> = snapshots
                    .iter()
                    .map(|s| format!("{}\t{} MB\t{}", s.name, s.size_mb, s.modified))
                    .collect();
                (value(&snapshots), lines.join("\n"))
            }
            SnapshotCommand::Save { name, snapshot: s } => {
                let name = current(name)?;
                snapshot::save(env, &name, &s, &log)?;
                (Value::Null, format!("saved '{s}'"))
            }
            SnapshotCommand::Restore { name, snapshot: s, yes } => {
                snapshot::restore(env, &name, &s, yes, &log)?;
                (Value::Null, format!("restored '{s}'; '{name}' is running"))
            }
            SnapshotCommand::Delete { name, snapshot: s, yes } => {
                snapshot::delete(env, &name, &s, yes, &log)?;
                (Value::Null, format!("deleted '{s}'"))
            }
        },
        Command::Backup(command) => match command {
            BackupCommand::List { name } => {
                let backups = backup::list(env, name.as_deref());
                let lines: Vec<String> = backups
                    .iter()
                    .map(|b| format!("{}\t{}\t{} MB\t{}", b.id, value(b.operation).as_str().unwrap_or(""), b.size_mb, b.created))
                    .collect();
                (value(&backups), lines.join("\n"))
            }
            BackupCommand::Restore { id, yes } => {
                backup::restore(env, &id, yes, &log)?;
                (Value::Null, format!("restored {id}"))
            }
            BackupCommand::Delete { id, yes } => {
                backup::delete(env, &id, yes, &log)?;
                (Value::Null, format!("deleted {id}"))
            }
        },
        Command::Image(command) => match command {
            ImageCommand::Install { package, yes } => {
                images::install(env, &package, yes, &log)?;
                (Value::Null, format!("{package} is installed"))
            }
            ImageCommand::Uninstall { package, yes } => {
                images::uninstall(env, &package, yes, &log)?;
                (Value::Null, format!("{package} is uninstalled"))
            }
        },
    })
}

fn fail(json: bool, error: &Error) -> i32 {
    if json {
        println!(
            "{}",
            json!({"ok": false, "error": {"code": error.kind.code(), "message": error.message}})
        );
    } else {
        eprintln!("error: {}", error.message);
    }
    error.kind.exit_code()
}

fn run() -> i32 {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            // --help and --version are not errors and keep their text output.
            if e.use_stderr() && std::env::args().any(|a| a == "--json") {
                return fail(true, &Error::usage(e.to_string().trim()));
            }
            let _ = e.print();
            return e.exit_code();
        }
    };
    let env = Env::discover(cli.sdk, cli.avd_home);
    match execute(cli.command, &env) {
        Ok((data, lines)) => {
            if cli.json {
                println!("{}", json!({"ok": true, "data": data}));
            } else if !lines.is_empty() {
                println!("{lines}");
            }
            0
        }
        Err(e) => fail(cli.json, &e),
    }
}

fn main() {
    #[cfg(windows)]
    keep_std_handles_private();
    std::process::exit(run());
}
