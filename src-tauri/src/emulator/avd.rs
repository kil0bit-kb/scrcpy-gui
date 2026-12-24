//! AVD discovery from `<avd home>/<name>.ini` and `<name>.avd/config.ini`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{images, runtime, sdk::Env, Avd, AvdState, Config, Error, Result};

/// Names become file names, so anything that could leave the AVD home is refused.
pub fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(Error::usage(format!(
            "invalid AVD name '{name}': use letters, digits, '.', '_' or '-', not starting with '.' or '-'"
        )))
    }
}

pub fn parse_ini(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

pub fn read_ini(path: &Path) -> Option<HashMap<String, String>> {
    std::fs::read(path).ok().map(|b| parse_ini(&String::from_utf8_lossy(&b)))
}

/// `2G`, `512 MB`, `2048` (MB) and `6442450944` (bytes) to megabytes.
pub fn size_mb(value: &str) -> Option<u64> {
    let v = value.trim().to_ascii_uppercase();
    let digits = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
    let n: u64 = v[..digits].parse().ok()?;
    match v[digits..].trim().trim_end_matches('B') {
        "G" => n.checked_mul(1024),
        "M" => Some(n),
        "K" => Some(n / 1024),
        // A bare number this large can only be a byte count.
        "" if n >= 1 << 22 => Some(n >> 20),
        "" => Some(n),
        _ => None,
    }
}

/// The folder an AVD's `.ini` points to, whether or not it exists.
fn folder(home: &Path, name: &str, ini: &HashMap<String, String>) -> PathBuf {
    let by_path = ini.get("path").map(PathBuf::from);
    let by_rel = ini.get("path.rel").and_then(|r| {
        // `path.rel` is relative to the folder that holds the AVD home.
        home.parent().map(|p| p.join(r.replace('\\', "/")))
    });
    [by_path.clone(), by_rel, Some(home.join(format!("{name}.avd")))]
        .into_iter()
        .flatten()
        .find(|p| p.is_dir())
        .or(by_path)
        .unwrap_or_else(|| home.join(format!("{name}.avd")))
}

/// AVDs as described on disk (all stopped), plus what could not be read.
pub fn scan_disk(env: &Env) -> (Vec<Avd>, Vec<String>) {
    let mut avds = Vec::new();
    let mut problems = Vec::new();
    let Ok(entries) = std::fs::read_dir(&env.avd_home) else {
        return (avds, problems);
    };
    for file in entries.flatten().map(|e| e.path()) {
        if file.extension().is_none_or(|e| e != "ini") || !file.is_file() {
            continue;
        }
        let Some(name) = file.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if validate_name(name).is_err() {
            problems.push(format!("AVD '{name}' skipped: unsupported name"));
            continue;
        }
        let dir = folder(&env.avd_home, name, &read_ini(&file).unwrap_or_default());
        let Some(ini) = read_ini(&dir.join("config.ini")) else {
            problems.push(format!("AVD '{name}': no config.ini in {}", dir.display()));
            continue;
        };
        let avd = describe(env, name, &dir, &ini);
        if !avd.image_installed {
            problems.push(format!("AVD '{name}': its system image is not installed"));
        }
        avds.push(avd);
    }
    avds.sort_by(|a, b| a.name.cmp(&b.name));
    (avds, problems)
}

fn describe(env: &Env, name: &str, dir: &Path, ini: &HashMap<String, String>) -> Avd {
    let get = |k: &str| ini.get(k).filter(|v| !v.is_empty()).cloned();
    let num = |k: &str| get(k).and_then(|v| v.parse().ok());
    let sysdir = get("image.sysdir.1").map(|s| s.replace('\\', "/").trim_matches('/').to_string());
    let image = sysdir.as_ref().and_then(|s| {
        let dir = env.sdk.as_ref()?.join(s);
        images::read(&dir, s)
    });
    let api_from_path = sysdir
        .as_ref()
        .and_then(|s| s.split('/').nth(1))
        .or(ini.get("target").map(String::as_str))
        .map(|s| s.trim_start_matches("android-").to_string());
    Avd {
        name: name.to_string(),
        state: AvdState::Stopped,
        mode: None,
        serial: None,
        adb_port: None,
        pid: None,
        android_version: image.as_ref().and_then(|i| i.android_version.clone()),
        api_level: image.as_ref().map(|i| i.api_level.clone()).or(api_from_path),
        abi: get("abi.type").or_else(|| image.as_ref().map(|i| i.abi.clone())),
        tag: get("tag.id").or_else(|| image.as_ref().map(|i| i.tag.clone())),
        path: dir.display().to_string(),
        image_package: sysdir.map(|s| s.replace('/', ";")),
        image_installed: image.is_some(),
        quick_boot_ready: runtime::quick_boot_ready(dir),
        optimized: dir.join(runtime::ORIGINALS).is_file(),
        maestro_args: None,
        config: Config {
            ram_mb: get("hw.ramSize").and_then(|v| size_mb(&v)),
            cores: num("hw.cpu.ncore"),
            width: num("hw.lcd.width"),
            height: num("hw.lcd.height"),
            density: num("hw.lcd.density"),
            storage_mb: get("disk.dataPartition.size").and_then(|v| size_mb(&v)),
            gpu: get("hw.gpu.mode"),
        },
    }
}

/// AVDs with their live state.
pub fn scan(env: &Env) -> (Vec<Avd>, Vec<String>) {
    let (mut avds, problems) = scan_disk(env);
    let running = super::process::scan(env);
    for avd in &mut avds {
        if let Some(p) = running.iter().find(|p| p.avd == avd.name) {
            runtime::apply_process(env, avd, p);
        }
    }
    (avds, problems)
}

pub fn list(env: &Env) -> Vec<Avd> {
    scan(env).0
}

/// Former names of a renamed AVD, kept in its folder.
pub const NAMES: &str = "scrcpy-emu-names.json";

pub fn former_names(dir: &Path) -> Vec<String> {
    std::fs::read(dir.join(NAMES))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The AVD that `name` means: one of that name, else the one that had it. An
/// unknown name comes back unchanged.
pub fn resolve(env: &Env, name: &str) -> Result<String> {
    let avds = scan_disk(env).0;
    if avds.iter().any(|a| a.name == name) {
        return Ok(name.into());
    }
    let had: Vec<&str> = avds
        .iter()
        .filter(|a| former_names(Path::new(&a.path)).iter().any(|n| n == name))
        .map(|a| a.name.as_str())
        .collect();
    match had[..] {
        [] => Ok(name.into()),
        [one] => Ok(one.into()),
        _ => Err(Error::usage(format!(
            "'{name}' is a former name of more than one AVD: {}",
            had.join(", ")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulator::testutil::temp_dir;

    #[test]
    fn names() {
        for ok in ["a", "Pixel_6.api-35", "zz_emu_test2"] {
            assert!(validate_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", "-x", ".x", "a/b", "a\\b", "a b", "../a", "é", "a;b"] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(size_mb("2G"), Some(2048));
        assert_eq!(size_mb("10G"), Some(10240));
        assert_eq!(size_mb("512 MB"), Some(512));
        assert_eq!(size_mb("2048"), Some(2048));
        assert_eq!(size_mb("6442450944"), Some(6144));
        assert_eq!(size_mb("800M"), Some(800));
        assert_eq!(size_mb("lots"), None);
    }

    #[test]
    fn parses_an_avd_and_reports_a_missing_folder() {
        let root = temp_dir("avd");
        let home = root.join("avd");
        let dir = home.join("one.avd");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(home.join("one.ini"), format!("path={}\n", dir.display())).unwrap();
        std::fs::write(home.join("gone.ini"), "path=/nowhere/gone.avd\n").unwrap();
        std::fs::write(
            dir.join("config.ini"),
            "hw.ramSize=2G\nhw.cpu.ncore = 4\nhw.lcd.width=1080\ndisk.dataPartition.size=6442450944\n\
             image.sysdir.1=system-images\\android-35\\google_apis\\x86_64\\\ntag.id=google_apis\n",
        )
        .unwrap();
        // Backups live inside the AVD home and must never show up as AVDs.
        let backup = home.join(".scrcpy-emu-backups/one-1/one.avd");
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("config.ini"), "").unwrap();
        std::fs::write(backup.parent().unwrap().join("one.ini"), "").unwrap();
        let env = Env { sdk: Some(root.join("sdk")), avd_home: home };
        let (avds, problems) = scan_disk(&env);
        assert_eq!(avds.len(), 1);
        let a = &avds[0];
        assert_eq!(a.config.ram_mb, Some(2048));
        assert_eq!(a.config.cores, Some(4));
        assert_eq!(a.config.width, Some(1080));
        assert_eq!(a.config.storage_mb, Some(6144));
        assert_eq!(a.api_level.as_deref(), Some("35"));
        assert_eq!(a.image_package.as_deref(), Some("system-images;android-35;google_apis;x86_64"));
        assert!(!a.image_installed);
        assert!(!a.optimized);
        std::fs::write(dir.join(runtime::ORIGINALS), "{}").unwrap();
        assert!(scan_disk(&env).0[0].optimized);
        assert!(problems.iter().any(|p| p.contains("'gone'")), "{problems:?}");
        std::fs::remove_dir_all(root).unwrap();
    }
}
