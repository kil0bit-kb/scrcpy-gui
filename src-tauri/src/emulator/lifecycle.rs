//! Create, rename, clone, delete, edit and wipe.

use std::fs::File;
use std::path::{Path, PathBuf};

use super::backup::{self, Operation, Scope, Txn};
use super::{
    avd, images, process, runtime, sdk::Env, Avd, Config, Error, ErrorKind, Log, Result, SystemImage,
};

/// The AVD, locked, known to be stopped and safe to change on disk.
pub(super) fn stopped(env: &Env, name: &str, log: Log) -> Result<(Avd, PathBuf, File)> {
    let dir = PathBuf::from(runtime::find_avd(env, name)?.path);
    let lock = runtime::lock_avd(&dir, log)?;
    let avd = runtime::find_avd(env, name)?;
    refuse_running(env, name)?;
    backup::guard(env, &dir)?;
    Ok((avd, dir, lock))
}

fn refuse_running(env: &Env, name: &str) -> Result<()> {
    if process::exists(env, name) {
        return Err(Error::usage(format!("'{name}' is running: stop it first")));
    }
    Ok(())
}

/// Neither an `.ini` nor a folder of this name may exist. Call under its lock.
fn free_name(env: &Env, name: &str) -> Result<()> {
    let taken = ["ini", "avd"].iter().any(|e| {
        std::fs::symlink_metadata(env.avd_home.join(format!("{name}.{e}"))).is_ok()
    });
    if taken {
        return Err(Error::usage(format!("an AVD named '{name}' already exists")));
    }
    refuse_running(env, name)
}

fn needs_confirmation(message: String) -> Error {
    Error::new(ErrorKind::NeedsConfirmation, message)
}

fn host_limits() -> (u64, u64) {
    let ram = sysinfo::System::new()
        .ok()
        .map(|mut s| {
            s.refresh_memory();
            s.total_memory() >> 20
        })
        .filter(|mb| *mb > 0)
        .unwrap_or(u64::MAX);
    let cores = std::thread::available_parallelism().map_or(u64::MAX, |n| n.get() as u64);
    (ram, cores)
}

/// The `config.ini` keys for the given settings; values outside the limits are
/// refused.
fn config_keys(config: &Config, (host_ram, host_cores): (u64, u64)) -> Result<Vec<(&'static str, String)>> {
    let mut keys = Vec::new();
    let fields = [
        ("RAM (MB)", "hw.ramSize", config.ram_mb, 512, host_ram, ""),
        ("CPU cores", "hw.cpu.ncore", config.cores, 1, host_cores, ""),
        ("width", "hw.lcd.width", config.width, 240, 7680, ""),
        ("height", "hw.lcd.height", config.height, 240, 7680, ""),
        ("density", "hw.lcd.density", config.density, 80, 960, ""),
        ("storage (MB)", "disk.dataPartition.size", config.storage_mb, 2048, 1 << 20, "M"),
    ];
    for (label, key, value, min, max, unit) in fields {
        let Some(value) = value else { continue };
        if !(min..=max).contains(&value) {
            return Err(Error::usage(format!("{label} must be between {min} and {max}")));
        }
        keys.push((key, format!("{value}{unit}")));
    }
    if let Some(gpu) = &config.gpu {
        // The value becomes a line of config.ini.
        if gpu.is_empty() || !gpu.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(Error::usage(format!("invalid GPU mode '{gpu}'")));
        }
        keys.push(("hw.gpu.mode", gpu.clone()));
        keys.push(("hw.gpu.enabled", if gpu == "off" { "no" } else { "yes" }.into()));
    }
    Ok(keys)
}

fn image_keys(image: &SystemImage) -> Vec<(&'static str, String)> {
    let arch = match image.abi.as_str() {
        "arm64-v8a" => "arm64",
        "armeabi-v7a" => "arm",
        other => other,
    };
    let separator = std::path::MAIN_SEPARATOR;
    let sysdir: String = image.package.split(';').map(|p| format!("{p}{separator}")).collect();
    vec![
        ("image.sysdir.1", sysdir),
        ("abi.type", image.abi.clone()),
        ("hw.cpu.arch", arch.into()),
        ("tag.id", image.tag.clone()),
        ("tag.display", image.tag_display.clone()),
        ("PlayStore.enabled", image.tag.contains("playstore").to_string()),
    ]
}

/// The API level as the package path names it (`android-35`).
fn target(image: &SystemImage) -> &str {
    image.package.split(';').nth(1).unwrap_or_default()
}

fn installed_image(env: &Env, package: &str) -> Result<SystemImage> {
    images::installed(env)
        .into_iter()
        .find(|i| i.package == package)
        .ok_or_else(|| Error::usage(format!("system image '{package}' is not installed")))
}

/// Replaces the values of the given keys and keeps every other line and its
/// place; keys that are missing are appended.
pub fn set_keys(text: &str, keys: &[(&str, String)]) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut missing: Vec<&(&str, String)> = keys.iter().collect();
    let mut out = String::new();
    for line in text.lines() {
        let key = line.split_once('=').map(|(k, _)| k.trim());
        match keys.iter().find(|(k, _)| Some(*k) == key) {
            Some((k, v)) => {
                out.push_str(&format!("{k}={v}"));
                missing.retain(|(m, _)| m != k);
            }
            None => out.push_str(line),
        }
        out.push_str(eol);
    }
    for (k, v) in missing {
        out.push_str(&format!("{k}={v}{eol}"));
    }
    out
}

const BASE_CONFIG: &str = "avd.ini.encoding=UTF-8
hw.accelerometer=yes
hw.audioInput=yes
hw.audioOutput=yes
hw.battery=yes
hw.camera.back=emulated
hw.camera.front=none
hw.dPad=no
hw.gps=yes
hw.keyboard=no
hw.mainKeys=no
hw.sdCard=no
hw.sensors.orientation=yes
hw.sensors.proximity=yes
hw.trackBall=no
runtime.network.latency=none
runtime.network.speed=full
vm.heapSize=228M
";

pub fn create(env: &Env, name: &str, image: &str, config: &Config, log: Log) -> Result<Avd> {
    avd::validate_name(name)?;
    let image = installed_image(env, image)?;
    let defaults = Config {
        ram_mb: config.ram_mb.or(Some(2048)),
        cores: config.cores.or(Some(4)),
        width: config.width.or(Some(1080)),
        height: config.height.or(Some(2400)),
        density: config.density.or(Some(420)),
        storage_mb: config.storage_mb.or(Some(6144)),
        gpu: config.gpu.clone().or(Some("auto".into())),
    };
    let mut keys = config_keys(&defaults, host_limits())?;
    keys.extend(image_keys(&image));
    keys.push(("AvdId", name.into()));
    keys.push(("avd.ini.displayname", name.into()));

    std::fs::create_dir_all(&env.avd_home)?;
    let dir = env.avd_home.join(format!("{name}.avd"));
    let _lock = runtime::lock_avd(&dir, log)?;
    free_name(env, name)?;
    Txn::run(|txn| {
        txn.dir(&dir)?;
        txn.write(&dir.join("config.ini"), set_keys(BASE_CONFIG, &keys).as_bytes())?;
        txn.write(
            &env.avd_home.join(format!("{name}.ini")),
            backup::ini_text(&dir, target(&image)).as_bytes(),
        )
    })?;
    runtime::find_avd(env, name)
}

/// A snapshot loads only if its recorded paths and names are the AVD's own.
/// Paths come in several spellings (`home\..\avd\x.avd`), so the folder is
/// matched as a path component.
fn renamed_hardware(text: &str, (old_folder, new_folder): (&str, &str), (old, new): (&str, &str)) -> String {
    let mut text = text.to_string();
    for before in ['\\', '/'] {
        for after in ['\\', '/', '\r', '\n'] {
            text = text.replace(&format!("{before}{old_folder}{after}"), &format!("{before}{new_folder}{after}"));
        }
    }
    text.split_inclusive('\n')
        .map(|line| match line.split_once('=') {
            Some((key, value)) if ["avd.name", "avd.id"].contains(&key.trim()) && value.trim() == old => {
                format!("{key}={}", value.replacen(old, new, 1))
            }
            _ => line.to_string(),
        })
        .collect()
}

/// Rewrites what names the AVD or its folder, after a rename or a clone.
pub(super) fn relocate(txn: &mut Txn, dir: &Path, from: &Path, old: &str, new: &str) -> Result<()> {
    let folder = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (old_folder, new_folder) = (folder(from), folder(dir));
    let mut files = vec![dir.join("hardware-qemu.ini")];
    let snapshots = dir.join("snapshots");
    if snapshots.is_dir() {
        files.extend(backup::entries(&snapshots)?.iter().map(|s| snapshots.join(s).join("hardware.ini")));
    }
    for file in files {
        let Ok(mut text) = std::fs::read_to_string(&file) else { continue };
        let before = text.clone();
        text = renamed_hardware(&text, (&old_folder, &new_folder), (old, new));
        if text != before {
            txn.write(&file, text.as_bytes())?;
        }
    }
    let config = dir.join("config.ini");
    let text = std::fs::read_to_string(&config)?;
    let values = avd::parse_ini(&text);
    let keys: Vec<(&str, String)> = ["AvdId", "avd.ini.displayname", "avd.id", "avd.name"]
        .into_iter()
        .filter(|k| values.get(*k).is_some_and(|v| v == old))
        .map(|k| (k, new.to_string()))
        .collect();
    if !keys.is_empty() {
        txn.write(&config, set_keys(&text, &keys).as_bytes())?;
    }
    Ok(())
}

/// Records or drops "quick boot is safe" after files were put in place.
pub(super) fn restamp(txn: &mut Txn, dir: &Path, quick: bool) -> Result<()> {
    let marker = dir.join(runtime::MARKER);
    if quick {
        txn.write(&marker, &[])?;
        runtime::write_marker(dir)
    } else {
        txn.remove_file(&marker)
    }
}

fn ini_for(env: &Env, name: &str, dir: &Path) -> String {
    let api = avd::read_ini(&env.avd_home.join(format!("{name}.ini")))
        .and_then(|i| i.get("target").cloned())
        .unwrap_or_default();
    backup::ini_text(dir, &api)
}

/// Both AVDs locked, the source stopped and the target name free.
fn source_and_target(env: &Env, old: &str, new: &str, log: Log) -> Result<(PathBuf, PathBuf, (File, Option<File>))> {
    avd::validate_name(new)?;
    let dir = PathBuf::from(runtime::find_avd(env, old)?.path);
    let new_dir = env.avd_home.join(format!("{new}.avd"));
    if old.eq_ignore_ascii_case(new) {
        return Err(Error::usage("the new name is the same as the old one"));
    }
    let locks = runtime::lock_two(&dir, &new_dir, log)?;
    runtime::find_avd(env, old)?;
    refuse_running(env, old)?;
    backup::guard(env, &dir)?;
    free_name(env, new)?;
    Ok((dir, new_dir, locks))
}

pub fn rename(env: &Env, old: &str, new: &str, log: Log) -> Result<Avd> {
    let (dir, new_dir, _locks) = source_and_target(env, old, new, log)?;
    let ini = env.avd_home.join(format!("{old}.ini"));
    let ini_new = ini_for(env, old, &new_dir);
    let quick = runtime::quick_boot_ready(&dir);
    let mut former = avd::former_names(&dir);
    former.retain(|n| n != old && n != new);
    former.push(old.into());
    let former = serde_json::to_vec(&former).map_err(|e| Error::failed(e.to_string()))?;
    Txn::run(|txn| {
        backup::follow_rename(txn, env, &dir, old, new)?;
        txn.mv(&dir, &new_dir)?;
        relocate(txn, &new_dir, &dir, old, new)?;
        txn.write(&env.avd_home.join(format!("{new}.ini")), ini_new.as_bytes())?;
        txn.remove_file(&ini)?;
        txn.write(&new_dir.join(avd::NAMES), &former)?;
        restamp(txn, &new_dir, quick)
    })?;
    runtime::find_avd(env, new)
}

/// Left behind by a run, not part of the device.
fn skip_in_clone(name: &str) -> bool {
    name.ends_with(".lock")
        || name.ends_with(".log")
        || ["tmpAdbCmds", "snapshot.trace", backup::ID_FILE, avd::NAMES].contains(&name)
}

/// A qcow2 overlay that names its base by absolute path would share it.
fn backing_name(path: &Path) -> Result<Option<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = File::open(path)?;
    let mut header = [0u8; 20];
    if file.read_exact(&mut header).is_err() || &header[..4] != b"QFI\xfb" {
        return Ok(None);
    }
    let offset = u64::from_be_bytes(header[8..16].try_into().unwrap_or_default());
    let length = u32::from_be_bytes(header[16..20].try_into().unwrap_or_default());
    if offset == 0 || length > 4096 {
        return Ok(None);
    }
    let mut name = vec![0; length as usize];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut name)?;
    Ok(Some(String::from_utf8_lossy(&name).into_owned()))
}

pub fn clone(env: &Env, source: &str, new: &str, log: Log) -> Result<Avd> {
    let (dir, new_dir, _locks) = source_and_target(env, source, new, log)?;
    let names: Vec<String> = backup::entries(&dir)?.into_iter().filter(|n| !skip_in_clone(n)).collect();
    for name in names.iter().filter(|n| n.ends_with(".qcow2")) {
        if backing_name(&dir.join(name))?.is_some_and(|b| Path::new(&b).is_absolute()) {
            return Err(Error::failed(format!("cannot clone: {name} refers to its base by absolute path")));
        }
    }
    backup::ensure_space(&env.avd_home, names.iter().map(|n| backup::size(&dir.join(n))).sum())?;
    let ini_new = ini_for(env, source, &new_dir);
    let quick = runtime::quick_boot_ready(&dir);

    // Copied aside and renamed, so a half copy never looks like an AVD.
    let temp = env.avd_home.join(format!("{}{new}-{}", backup::TEMP, std::process::id()));
    Txn::run(|txn| {
        txn.dir(&temp)?;
        for name in &names {
            log(&format!("copying {name}"));
            txn.copy(&dir.join(name), &temp.join(name))?;
        }
        txn.mv(&temp, &new_dir)?;
        relocate(txn, &new_dir, &dir, source, new)?;
        txn.write(&env.avd_home.join(format!("{new}.ini")), ini_new.as_bytes())?;
        restamp(txn, &new_dir, quick)
    })?;
    runtime::find_avd(env, new)
}

fn snapshot_count(dir: &Path) -> usize {
    super::snapshot::names(dir).len()
}

/// Moves the AVD into a backup and returns the backup id.
pub fn delete(env: &Env, name: &str, confirmed: bool, log: Log) -> Result<String> {
    let (_, dir, _lock) = stopped(env, name, log)?;
    if !confirmed {
        return Err(needs_confirmation(format!(
            "deleting '{name}' removes the virtual device, its apps and user data and {} snapshot(s) (a backup is kept)",
            snapshot_count(&dir)
        )));
    }
    Txn::run(|txn| {
        let saved = backup::begin(txn, env, name, &dir, Operation::Delete, Scope::Folder, true)?;
        txn.mv(&env.avd_home.join(format!("{name}.ini")), &saved.join("avd.ini"))?;
        txn.mv(&dir, &saved.join("files").join("avd"))?;
        backup::seal(txn, &saved)?;
        Ok(id_of(&saved))
    })
}

fn id_of(backup: &Path) -> String {
    backup.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn move_state(txn: &mut Txn, dir: &Path, saved: &Path) -> Result<()> {
    for entry in backup::state_entries(dir)? {
        txn.mv(&dir.join(&entry), &saved.join("files").join(&entry))?;
    }
    Ok(())
}

/// Factory reset. `config.ini` stays.
pub fn wipe(env: &Env, name: &str, confirmed: bool, log: Log) -> Result<String> {
    let (_, dir, _lock) = stopped(env, name, log)?;
    if !confirmed {
        return Err(needs_confirmation(format!(
            "wiping '{name}' erases its apps, user data and {} snapshot(s) (a backup is kept)",
            snapshot_count(&dir)
        )));
    }
    Txn::run(|txn| {
        let saved = backup::begin(txn, env, name, &dir, Operation::Wipe, Scope::State, true)?;
        move_state(txn, &dir, &saved)?;
        backup::seal(txn, &saved)?;
        Ok(id_of(&saved))
    })
}

/// Changes only the given settings. A new system image or storage size needs a
/// wipe: the guest cannot resize or re-base its data partition.
pub fn edit(env: &Env, name: &str, config: &Config, image: Option<&str>, confirmed: bool, log: Log) -> Result<()> {
    let (avd, dir, _lock) = stopped(env, name, log)?;
    let image = match image.filter(|p| Some(*p) != avd.image_package.as_deref()) {
        Some(package) => Some(installed_image(env, package)?),
        None => None,
    };
    let now = &avd.config;
    let changed = |new: &Option<u64>, old: Option<u64>| new.filter(|v| Some(*v) != old);
    let config = Config {
        ram_mb: changed(&config.ram_mb, now.ram_mb),
        cores: changed(&config.cores, now.cores),
        width: changed(&config.width, now.width),
        height: changed(&config.height, now.height),
        density: changed(&config.density, now.density),
        storage_mb: changed(&config.storage_mb, now.storage_mb),
        gpu: config.gpu.clone().filter(|g| Some(g) != now.gpu.as_ref()),
    };
    let mut keys = config_keys(&config, host_limits())?;
    keys.extend(image.iter().flat_map(image_keys));
    if keys.is_empty() {
        log("nothing to change");
        return Ok(());
    }
    let wipes = image.is_some() || config.storage_mb.is_some();
    if wipes && !confirmed {
        return Err(needs_confirmation(format!(
            "changing the {} of '{name}' erases its apps, user data and {} snapshot(s) (a backup is kept)",
            if image.is_some() { "system image" } else { "storage size" },
            snapshot_count(&dir)
        )));
    }
    let path = dir.join("config.ini");
    let text = std::fs::read_to_string(&path)?;
    let operation = if image.is_some() { Operation::Image } else { Operation::Edit };
    let scope = if wipes { Scope::State } else { Scope::Config };
    Txn::run(|txn| {
        let saved = backup::begin(txn, env, name, &dir, operation, scope, wipes)?;
        if wipes {
            move_state(txn, &dir, &saved)?;
        }
        backup::seal(txn, &saved)?;
        txn.write(&path, set_keys(&text, &keys).as_bytes())?;
        if let Some(image) = &image {
            txn.write(&env.avd_home.join(format!("{name}.ini")), backup::ini_text(&dir, target(image)).as_bytes())?;
        }
        Ok(())
    })?;
    log("the next boot is cold");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn hardware_files_follow_the_new_name() {
        let text = "a.path = C:\\h\\..\\avd\\one.avd\\cache.img\r\nb = /h/xone.avd/i\r\navd.name = one\r\nc = one\r\n";
        assert_eq!(
            super::renamed_hardware(text, ("one.avd", "two.avd"), ("one", "two")),
            "a.path = C:\\h\\..\\avd\\two.avd\\cache.img\r\nb = /h/xone.avd/i\r\navd.name = two\r\nc = one\r\n"
        );
    }
}
