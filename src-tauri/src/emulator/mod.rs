//! Android emulator management without any Tauri dependency: the GUI and the
//! `scrcpy-emu` CLI are thin front ends over this module.

pub mod avd;
pub mod backup;
pub mod images;
pub mod lifecycle;
pub mod process;
pub mod runtime;
pub mod screen;
pub mod sdk;
pub mod snapshot;
#[cfg(test)]
mod tests_data;

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Failed,
    Usage,
    Unhealthy,
    Refused,
    NeedsConfirmation,
}

impl ErrorKind {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Failed => 1,
            Self::Usage => 2,
            Self::Unhealthy => 3,
            Self::Refused => 4,
            Self::NeedsConfirmation => 5,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Usage => "usage",
            Self::Unhealthy => "unhealthy",
            Self::Refused => "refused",
            Self::NeedsConfirmation => "needs_confirmation",
        }
    }
}

#[derive(Debug)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
    /// Undoing the operation failed too, so the AVD must not be used as it is.
    pub dirty: bool,
}

impl Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), dirty: false }
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Failed, message)
    }
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Usage, message)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::failed(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Receives human-readable progress lines.
pub type Log<'a> = &'a dyn Fn(&str);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AvdState {
    Stopped,
    Booting,
    Running,
    Unhealthy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Headless,
    Windowed,
}

#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub ram_mb: Option<u64>,
    pub cores: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub density: Option<u64>,
    pub storage_mb: Option<u64>,
    pub gpu: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Avd {
    pub name: String,
    pub state: AvdState,
    pub mode: Option<Mode>,
    pub serial: Option<String>,
    pub adb_port: Option<u16>,
    pub pid: Option<u32>,
    pub android_version: Option<String>,
    pub api_level: Option<String>,
    pub abi: Option<String>,
    pub tag: Option<String>,
    pub path: String,
    pub image_package: Option<String>,
    pub image_installed: bool,
    pub quick_boot_ready: bool,
    /// `optimize on` is in effect (its record of the originals exists).
    pub optimized: bool,
    pub maestro_args: Option<Vec<String>>,
    pub config: Config,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemImage {
    pub package: String,
    pub api_level: String,
    pub android_version: Option<String>,
    pub tag: String,
    pub tag_display: String,
    pub abi: String,
    pub installed: bool,
    pub path: Option<String>,
    pub size_mb: Option<u64>,
    pub used_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub sdk_path: Option<String>,
    pub avd_home: String,
    pub avds: Vec<Avd>,
    /// Installed images only.
    pub images: Vec<SystemImage>,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartResult {
    pub avd: Avd,
    pub already_running: bool,
    /// "quick" or "cold"; `None` when the emulator was already running.
    pub boot: Option<&'static str>,
    pub recovered: bool,
    pub seconds: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub name: String,
    pub size_mb: u64,
    /// RFC 3339.
    pub modified: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    pub id: String,
    pub avd: String,
    pub operation: backup::Operation,
    /// RFC 3339.
    pub created: String,
    pub size_mb: u64,
}

pub fn overview(env: &sdk::Env) -> Overview {
    let (avds, mut problems) = avd::scan(env);
    let mut images = images::installed(env);
    for image in &mut images {
        image.used_by = avds
            .iter()
            .filter(|a| a.image_package.as_deref() == Some(image.package.as_str()))
            .map(|a| a.name.clone())
            .collect();
    }
    problems.splice(0..0, env.problems());
    problems.extend(backup::leftovers(env));
    Overview {
        sdk_path: env.sdk.as_ref().map(|p| p.display().to_string()),
        avd_home: env.avd_home.display().to_string(),
        avds,
        images,
        problems,
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::PathBuf;

    /// A fresh directory under the system temp folder.
    pub fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir()
            .join(format!("scrcpy-emu-test-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
