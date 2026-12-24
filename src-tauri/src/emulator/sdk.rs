//! SDK and AVD home discovery. No location is hard-coded beyond the OS default.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Env {
    pub sdk: Option<PathBuf>,
    pub avd_home: PathBuf,
}

pub const EXE: &str = std::env::consts::EXE_SUFFIX;

impl Env {
    /// An explicit path is authoritative: falling back from a mistyped
    /// `--avd-home` would act on AVDs the caller did not mean.
    pub fn discover(sdk: Option<PathBuf>, avd_home: Option<PathBuf>) -> Env {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let path: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        Env {
            sdk: sdk.or_else(|| pick_sdk(sdk_candidates(&var, &path))),
            avd_home: avd_home
                .or_else(|| resolve_avd_home(&var))
                .unwrap_or_else(|| PathBuf::from(".android/avd")),
        }
    }

    pub fn emulator(&self) -> Option<PathBuf> {
        self.tool("emulator", "emulator")
    }

    /// The SDK's adb, otherwise whatever `adb` PATH resolves to.
    pub fn adb(&self) -> PathBuf {
        self.tool("platform-tools", "adb").unwrap_or_else(|| PathBuf::from("adb"))
    }

    fn tool(&self, dir: &str, name: &str) -> Option<PathBuf> {
        let p = self.sdk.as_ref()?.join(dir).join(format!("{name}{EXE}"));
        p.is_file().then_some(p)
    }

    pub fn problems(&self) -> Vec<String> {
        match &self.sdk {
            None => vec!["Android SDK not found: set ANDROID_HOME or pass --sdk".into()],
            Some(sdk) => {
                let mut out = Vec::new();
                if self.emulator().is_none() {
                    out.push(format!("Android emulator is not installed in {}", sdk.display()));
                }
                if self.tool("platform-tools", "adb").is_none() {
                    out.push(format!("platform-tools are not installed in {}", sdk.display()));
                }
                out
            }
        }
    }
}

/// The first candidate with an emulator, else the first with platform-tools: a
/// lone `platform-tools` download on PATH must not hide the real SDK.
fn pick_sdk(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    ["emulator", "platform-tools"]
        .iter()
        .find_map(|dir| candidates.iter().find(|c| c.join(dir).is_dir()).cloned())
}

fn home(var: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn sdk_candidates(var: &dyn Fn(&str) -> Option<String>, path: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(|k| var(k))
        .map(PathBuf::from)
        .collect();
    for tool in ["emulator", "adb"] {
        let file = format!("{tool}{EXE}");
        if let Some(dir) = path.iter().find(|d| d.join(&file).is_file()) {
            out.extend(dir.parent().map(Path::to_path_buf));
        }
    }
    let default = if cfg!(windows) {
        var("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Android").join("Sdk"))
    } else if cfg!(target_os = "macos") {
        home(var).map(|h| h.join("Library/Android/sdk"))
    } else {
        home(var).map(|h| h.join("Android/Sdk"))
    };
    out.extend(default);
    out
}

/// The first candidate folder that exists, else the default one.
pub fn resolve_avd_home(var: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let candidates = avd_home_candidates(var);
    candidates.iter().find(|c| c.is_dir()).or(candidates.last()).cloned()
}

fn avd_home_candidates(var: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = var("ANDROID_AVD_HOME").map(PathBuf::from).into_iter().collect();
    for key in ["ANDROID_USER_HOME", "ANDROID_EMULATOR_HOME"] {
        out.extend(var(key).map(|d| PathBuf::from(d).join("avd")));
    }
    out.extend(home(var).map(|h| h.join(".android").join("avd")));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulator::testutil::temp_dir;

    #[test]
    fn stale_variable_is_skipped_and_order_is_kept() {
        let root = temp_dir("sdk");
        let real = root.join("real");
        std::fs::create_dir_all(real.join("platform-tools")).unwrap();
        std::fs::write(real.join("platform-tools").join(format!("adb{EXE}")), "").unwrap();
        let var = |k: &str| match k {
            "ANDROID_HOME" => Some(root.join("stale").display().to_string()),
            "ANDROID_SDK_ROOT" => Some(root.join("root").display().to_string()),
            "LOCALAPPDATA" | "HOME" | "USERPROFILE" => Some(root.display().to_string()),
            _ => None,
        };
        let c = sdk_candidates(&var, &[real.join("platform-tools")]);
        assert_eq!(c[0], root.join("stale"));
        assert_eq!(c[1], root.join("root"));
        assert_eq!(c[2], real);
        assert_eq!(c.len(), 4);
        assert_eq!(pick_sdk(c.clone()), Some(real.clone()));
        let full = root.join("full");
        std::fs::create_dir_all(full.join("emulator")).unwrap();
        assert_eq!(pick_sdk(vec![real, full.clone()]), Some(full));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn avd_home_order() {
        let var = |k: &str| Some(format!("/{k}"));
        let c = avd_home_candidates(&var);
        assert_eq!(c[0], PathBuf::from("/ANDROID_AVD_HOME"));
        assert_eq!(c[1], PathBuf::from("/ANDROID_USER_HOME").join("avd"));
        assert_eq!(c[2], PathBuf::from("/ANDROID_EMULATOR_HOME").join("avd"));
        assert_eq!(c.len(), 4);
    }
}
