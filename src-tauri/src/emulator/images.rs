//! System images: what the SDK holds, and installing through its own tool.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::process;
use super::{avd, avd::read_ini, sdk::Env, sdk::EXE, Error, ErrorKind, Log, Result, SystemImage};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    /// The Android CLI, which replaces sdkmanager.
    Cli,
    SdkManager,
}

fn find_tool(sdk: &Path) -> Option<(PathBuf, Tool)> {
    let root = sdk.join("cmdline-tools");
    let mut versions = vec!["latest".to_string()];
    let mut others = subdirs(&root);
    others.sort();
    versions.extend(others.into_iter().rev());
    let script = if cfg!(windows) { ".bat" } else { "" };
    let names = [
        (format!("android{EXE}"), Tool::Cli),
        (format!("android{script}"), Tool::Cli),
        (format!("sdkmanager{script}"), Tool::SdkManager),
    ];
    versions.iter().find_map(|v| {
        let bin = root.join(v).join("bin");
        names.iter().map(|(n, t)| (bin.join(n), *t)).find(|(p, _)| p.is_file())
    })
}

#[derive(Debug, Clone, Copy)]
pub enum Action<'a> {
    List,
    Install(&'a str),
    Remove(&'a str),
}

pub fn arguments(tool: Tool, sdk: &Path, action: Action) -> Vec<String> {
    let sdk = sdk.display();
    match tool {
        Tool::Cli => {
            let mut out = vec![format!("--sdk={sdk}"), "sdk".into()];
            match action {
                Action::List => out.extend(["list".into(), "--all".into()]),
                Action::Install(p) => out.extend(["install".into(), p.replace(';', "/")]),
                Action::Remove(p) => out.extend(["remove".into(), p.replace(';', "/")]),
            }
            out
        }
        Tool::SdkManager => {
            let root = format!("--sdk_root={sdk}");
            match action {
                Action::List => vec![root, "--list".into()],
                Action::Install(p) => vec![root, p.into()],
                Action::Remove(p) => vec![root, "--uninstall".into(), p.into()],
            }
        }
    }
}

/// `system-images;<api>;<tag>;<abi>`, each part a plain name.
pub fn check_package(package: &str) -> Result<()> {
    let parts: Vec<&str> = package.split(';').collect();
    if parts.len() == 4 && parts[0] == "system-images" && parts.iter().all(|p| avd::validate_name(p).is_ok()) {
        Ok(())
    } else {
        Err(Error::usage(format!("not a system image package: '{package}'")))
    }
}

/// The image packages a listing of either tool mentions.
pub fn parse_list(out: &str) -> Vec<String> {
    let mut packages: Vec<String> = out
        .lines()
        .filter_map(|l| l.split([' ', '\t', '|']).find(|w| !w.is_empty()))
        .filter(|w| w.starts_with("system-images"))
        .map(|w| w.replace('/', ";"))
        .filter(|p| check_package(p).is_ok())
        .collect();
    packages.sort();
    packages.dedup();
    packages
}

fn run_tool(env: &Env, action: Action, input: Option<&str>, timeout: Duration) -> Result<String> {
    let sdk = env.sdk.as_ref().ok_or_else(|| Error::failed("Android SDK not found"))?;
    let (program, tool) = find_tool(sdk).ok_or_else(|| {
        Error::failed(format!("install the Android SDK command-line tools into {}", sdk.display()))
    })?;
    let mut command = process::command(&program);
    command.args(arguments(tool, sdk, action));
    match process::run_with(&mut command, input, timeout)? {
        (true, out) => Ok(out),
        (false, out) => Err(Error::failed(format!("the SDK tool failed: {out}"))),
    }
}

/// Every image the repository offers, marked when it is installed.
pub fn available(env: &Env) -> Result<Vec<SystemImage>> {
    let have = installed(env);
    let out = run_tool(env, Action::List, None, Duration::from_secs(180))?;
    Ok(parse_list(&out)
        .into_iter()
        .map(|package| {
            if let Some(image) = have.iter().find(|i| i.package == package) {
                return image.clone();
            }
            let parts: Vec<&str> = package.split(';').collect();
            SystemImage {
                api_level: parts[1].trim_start_matches("android-").into(),
                android_version: None,
                tag: parts[2].into(),
                tag_display: parts[2].into(),
                abi: parts[3].into(),
                installed: false,
                path: None,
                size_mb: None,
                used_by: Vec::new(),
                package,
            }
        })
        .collect())
}

fn folder(env: &Env, package: &str) -> Option<PathBuf> {
    Some(package.split(';').fold(env.sdk.clone()?, |dir, part| dir.join(part)))
}

fn is_installed(env: &Env, package: &str) -> bool {
    installed(env).iter().any(|i| i.package == package)
}

/// `confirmed` also accepts the image's licence.
pub fn install(env: &Env, package: &str, confirmed: bool, log: Log) -> Result<()> {
    check_package(package)?;
    if is_installed(env, package) {
        log(&format!("{package} is already installed"));
        return Ok(());
    }
    if !confirmed {
        return Err(Error::new(
            ErrorKind::NeedsConfirmation,
            format!("installing {package} downloads several hundred MB or more and accepts its licence"),
        ));
    }
    log(&format!("downloading and installing {package}; this can take a long time"));
    // Answers any licence prompt; the caller has accepted.
    run_tool(env, Action::Install(package), Some(&"y\n".repeat(20)), Duration::from_secs(3600))?;
    if !is_installed(env, package) {
        return Err(Error::failed(format!("the SDK tool ran, but {package} is not installed")));
    }
    log(&format!("installed {package}"));
    Ok(())
}

pub fn uninstall(env: &Env, package: &str, confirmed: bool, log: Log) -> Result<()> {
    check_package(package)?;
    if !is_installed(env, package) {
        return Err(Error::usage(format!("{package} is not installed")));
    }
    let users: Vec<String> = avd::scan_disk(env)
        .0
        .into_iter()
        .filter(|a| a.image_package.as_deref() == Some(package))
        .map(|a| a.name)
        .collect();
    if !users.is_empty() {
        return Err(Error::new(ErrorKind::Refused, format!("{package} is used by: {}", users.join(", "))));
    }
    if !confirmed {
        return Err(Error::new(
            ErrorKind::NeedsConfirmation,
            format!("uninstalling {package} removes the image; it has to be downloaded again to be used"),
        ));
    }
    run_tool(env, Action::Remove(package), None, Duration::from_secs(600))?;
    if folder(env, package).is_some_and(|f| f.join("system.img").exists()) {
        return Err(Error::failed(format!("the SDK tool ran, but {package} is still there")));
    }
    log(&format!("uninstalled {package}"));
    Ok(())
}

/// Reads the image in `dir`; `rel` is `system-images/<api>/<tag>/<abi>`.
pub fn read(dir: &Path, rel: &str) -> Option<SystemImage> {
    let parts: Vec<&str> = rel.split('/').collect();
    let &[_, api, tag, abi] = parts.as_slice() else {
        return None;
    };
    let props = read_ini(&dir.join("source.properties"));
    if props.is_none() && !dir.join("system.img").is_file() {
        return None;
    }
    let props = props.unwrap_or_default();
    let prop = |k: &str, fallback: &str| props.get(k).cloned().unwrap_or_else(|| fallback.to_string());
    let build = read_ini(&dir.join("build.prop")).unwrap_or_default();
    let tag = prop("SystemImage.TagId", tag);
    Some(SystemImage {
        package: parts.join(";"),
        api_level: prop("AndroidVersion.ApiLevel", api.trim_start_matches("android-")),
        android_version: build
            .get("ro.system.build.version.release")
            .or_else(|| build.get("ro.build.version.release"))
            .cloned(),
        tag_display: prop("SystemImage.TagDisplay", &tag),
        tag,
        abi: prop("SystemImage.Abi", abi),
        installed: true,
        path: Some(dir.display().to_string()),
        size_mb: None,
        used_by: Vec::new(),
    })
}

fn size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

fn subdirs(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

pub fn installed(env: &Env) -> Vec<SystemImage> {
    let Some(sdk) = &env.sdk else {
        return Vec::new();
    };
    let root = sdk.join("system-images");
    let mut out = Vec::new();
    for api in subdirs(&root) {
        for tag in subdirs(&root.join(&api)) {
            for abi in subdirs(&root.join(&api).join(&tag)) {
                let dir = root.join(&api).join(&tag).join(&abi);
                if let Some(mut image) = read(&dir, &format!("system-images/{api}/{tag}/{abi}")) {
                    image.size_mb = Some(size(&dir) >> 20);
                    out.push(image);
                }
            }
        }
    }
    out.sort_by(|a, b| a.package.cmp(&b.package));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emulator::testutil::temp_dir;

    #[test]
    fn tool_arguments_and_listing() {
        let sdk = Path::new("sdk");
        let package = "system-images;android-24;default;x86";
        assert_eq!(
            arguments(Tool::Cli, sdk, Action::Install(package)),
            ["--sdk=sdk", "sdk", "install", "system-images/android-24/default/x86"]
        );
        assert_eq!(arguments(Tool::Cli, sdk, Action::List), ["--sdk=sdk", "sdk", "list", "--all"]);
        assert_eq!(
            arguments(Tool::SdkManager, sdk, Action::Remove(package)),
            ["--sdk_root=sdk", "--uninstall", package]
        );
        assert_eq!(arguments(Tool::SdkManager, sdk, Action::List), ["--sdk_root=sdk", "--list"]);
        let cli = "Installed packages:\n  emulator   37.3\n  system-images/android-24/default/x86   8.0.0   Intel\n";
        let old = "  system-images;android-24;default;x86 | 8 | Intel\n  system-images;android-35;google_apis;x86_64 | 9";
        assert_eq!(parse_list(cli), [package]);
        assert_eq!(parse_list(old), [package, "system-images;android-35;google_apis;x86_64"]);
        for bad in ["system-images;..;a;b", "platforms;android-35", "system-images;a;b;c d", "system-images;a;b"] {
            assert!(check_package(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn version_from_build_prop_and_tag_from_path() {
        let root = temp_dir("img");
        let dir = root.join("system-images/android-35/google_apis/x86_64");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("system.img"), "x").unwrap();
        std::fs::write(dir.join("build.prop"), "ro.system.build.version.release=15\n").unwrap();
        let env = Env { sdk: Some(root.clone()), avd_home: root.clone() };
        let images = installed(&env);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].package, "system-images;android-35;google_apis;x86_64");
        assert_eq!(images[0].api_level, "35");
        assert_eq!(images[0].android_version.as_deref(), Some("15"));
        assert_eq!(images[0].tag, "google_apis");
        std::fs::remove_dir_all(root).unwrap();
    }
}
