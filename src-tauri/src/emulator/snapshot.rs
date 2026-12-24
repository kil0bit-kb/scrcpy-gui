//! Named snapshots. Restore and delete stop a running emulator first, so the
//! backup taken before them is consistent.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::backup::{self, Operation, Scope, Txn};
use super::process::{self, adb};
use super::runtime::{self, ORIGINALS};
use super::{avd, sdk::Env, Error, Log, Result, Snapshot};

const QUICK_BOOT: &str = "default_boot";

pub(super) fn names(dir: &Path) -> Vec<String> {
    let root = dir.join("snapshots");
    backup::entries(&root)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| root.join(n).join("snapshot.pb").is_file())
        .collect()
}

pub fn list(env: &Env, name: &str) -> Result<Vec<Snapshot>> {
    let dir = PathBuf::from(runtime::find_avd(env, name)?.path);
    Ok(names(&dir)
        .into_iter()
        .map(|snapshot| {
            let folder = dir.join("snapshots").join(&snapshot);
            let modified = std::fs::metadata(folder.join("snapshot.pb"))
                .and_then(|m| m.modified())
                .map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339())
                .unwrap_or_default();
            Snapshot { name: snapshot, size_mb: backup::size(&folder) >> 20, modified }
        })
        .collect())
}

fn existing(dir: &Path, snapshot: &str) -> Result<()> {
    avd::validate_name(snapshot).map_err(|_| Error::usage(format!("invalid snapshot name '{snapshot}'")))?;
    if names(dir).iter().any(|n| n == snapshot) {
        Ok(())
    } else {
        Err(Error::usage(format!("no snapshot '{snapshot}'")))
    }
}

pub fn save(env: &Env, name: &str, snapshot: &str, log: Log) -> Result<()> {
    avd::validate_name(snapshot).map_err(|_| Error::usage(format!("invalid snapshot name '{snapshot}'")))?;
    if snapshot == QUICK_BOOT {
        return Err(Error::usage("'default_boot' is the quick boot snapshot: pick another name"));
    }
    let dir = PathBuf::from(runtime::find_avd(env, name)?.path);
    let _lock = runtime::lock_avd(&dir, log)?;
    if names(&dir).iter().any(|n| n.eq_ignore_ascii_case(snapshot)) {
        return Err(Error::usage(format!("snapshot '{snapshot}' exists: delete it first")));
    }
    let serial = runtime::healthy_serial(env, name)?;
    log(&format!("saving snapshot '{snapshot}'"));
    let reply = adb(env, &serial, &["emu", "avd", "snapshot", "save", snapshot], 300)?;
    if !runtime::console_ok(&reply) || !dir.join("snapshots").join(snapshot).join("snapshot.pb").is_file() {
        return Err(Error::failed(format!("the emulator did not save the snapshot: {reply}")));
    }
    // The settings record belongs to the guest state that was just saved.
    let originals = dir.join(ORIGINALS);
    if originals.is_file() {
        std::fs::copy(&originals, dir.join("snapshots").join(snapshot).join(ORIGINALS))?;
    }
    Ok(())
}

/// The emulator refuses to load a snapshot taken on other hardware; say so
/// before anything is touched.
fn check_compatible(dir: &Path, snapshot: &str) -> Result<()> {
    let config = avd::read_ini(&dir.join("config.ini")).unwrap_or_default();
    let Some(saved) = avd::read_ini(&dir.join("snapshots").join(snapshot).join("hardware.ini")) else {
        return Ok(());
    };
    for key in ["hw.cpu.ncore", "hw.lcd.width", "hw.lcd.height", "hw.lcd.density"] {
        if let (Some(then), Some(now)) = (saved.get(key), config.get(key)) {
            if then != now {
                return Err(Error::failed(format!(
                    "snapshot '{snapshot}' was taken with {key}={then}, the AVD now has {now}"
                )));
            }
        }
    }
    let slashes = |s: &String| s.replace('\\', "/").trim_matches('/').to_string();
    if let (Some(then), Some(now)) = (saved.get("disk.systemPartition.initPath"), config.get("image.sysdir.1")) {
        if !slashes(then).contains(&slashes(now)) {
            return Err(Error::failed(format!("snapshot '{snapshot}' was taken with another system image")));
        }
    }
    Ok(())
}

/// Stops a running emulator and returns how to start it again.
fn stop_if_running(env: &Env, name: &str, dir: &Path, log: Log) -> Result<Option<Option<u16>>> {
    let Some(running) = process::find(env, name) else { return Ok(None) };
    runtime::stop_locked(env, name, dir, true, log)?;
    Ok(Some(running.port))
}

/// `before` is the port of the emulator that was stopped, if one was.
fn start_again(env: &Env, name: &str, before: Option<Option<u16>>, log: Log) -> Result<()> {
    let Some(port) = before else { return Ok(()) };
    let options = runtime::StartOptions {
        timeout: Duration::from_secs(180),
        ..Default::default()
    };
    let avd = runtime::find_avd(env, name)?;
    runtime::start_locked(env, &avd, &options, port, log).map(|_| ())
}

/// Backs up the disks, then runs `change` on them; a failure puts them back.
fn protected(
    env: &Env,
    name: &str,
    dir: &Path,
    operation: Operation,
    change: impl FnOnce(&mut Txn) -> Result<()>,
) -> Result<()> {
    backup::guard(env, dir)?;
    let entries = backup::state_entries(dir)?;
    backup::ensure_space(&env.avd_home, entries.iter().map(|e| backup::size(&dir.join(e))).sum())?;
    Txn::run(|txn| {
        let backup = backup::begin(txn, env, name, dir, operation, Scope::State, false)?;
        let saved = backup.join("files");
        for entry in &entries {
            txn.copy(&dir.join(entry), &saved.join(entry))?;
        }
        backup::seal(txn, &backup)?;
        let (env, name) = (env.clone(), name.to_string());
        txn.protect_state(dir, &saved, move || runtime::ensure_gone(&env, &name));
        change(txn)
    })
}

/// Rolls the disks back to the snapshot and leaves the emulator running.
pub fn restore(env: &Env, name: &str, snapshot: &str, confirmed: bool, log: Log) -> Result<()> {
    let avd = runtime::find_avd(env, name)?;
    let dir = PathBuf::from(&avd.path);
    if snapshot == QUICK_BOOT {
        return Err(Error::usage("'default_boot' is restored by starting the emulator"));
    }
    let _lock = runtime::lock_avd(&dir, log)?;
    existing(&dir, snapshot)?;
    if !avd.image_installed {
        return Err(Error::failed(format!("the system image of '{name}' is not installed")));
    }
    check_compatible(&dir, snapshot)?;
    if !confirmed {
        return Err(Error::new(
            super::ErrorKind::NeedsConfirmation,
            format!("restoring '{snapshot}' loses everything '{name}' changed since it was taken (a backup is kept)"),
        ));
    }
    let before = stop_if_running(env, name, &dir, log)?;
    let result = protected(env, name, &dir, Operation::SnapshotRestore, |txn| {
        txn.remove_file(&dir.join(runtime::MARKER))?;
        let saved = dir.join("snapshots").join(snapshot).join(ORIGINALS);
        match std::fs::read(saved) {
            Ok(originals) => txn.write(&dir.join(ORIGINALS), &originals)?,
            Err(_) => txn.remove_file(&dir.join(ORIGINALS))?,
        }
        txn.step()?;
        runtime::start_snapshot(env, &avd, snapshot, before.flatten(), log)
    });
    match result {
        Ok(()) => Ok(()),
        // The disks are not as they were: starting would use them.
        Err(e) if e.dirty => Err(e),
        Err(e) => {
            log("the restore failed; the AVD is as it was before");
            if let Err(again) = start_again(env, name, before, log) {
                log(&format!("could not start '{name}' again: {again}"));
            }
            Err(e)
        }
    }
}

fn qemu_img(env: &Env, args: &[&str], disk: &Path) -> Result<String> {
    let program = env
        .sdk
        .as_ref()
        .map(|sdk| sdk.join("emulator").join(format!("qemu-img{}", super::sdk::EXE)))
        .filter(|p| p.is_file())
        .ok_or_else(|| Error::failed("qemu-img is not installed with the emulator"))?;
    let mut command = process::command(&program);
    command.args(args).arg(disk);
    match process::run(&mut command, Duration::from_secs(300))? {
        (true, out) => Ok(out),
        (false, out) => Err(Error::failed(format!("qemu-img failed on {}: {out}", disk.display()))),
    }
}

/// Whether `qemu-img snapshot -l` lists this tag.
fn has_tag(listing: &str, tag: &str) -> bool {
    listing.lines().any(|l| l.split_whitespace().nth(1) == Some(tag))
}

pub fn delete(env: &Env, name: &str, snapshot: &str, confirmed: bool, log: Log) -> Result<()> {
    let dir = PathBuf::from(runtime::find_avd(env, name)?.path);
    let _lock = runtime::lock_avd(&dir, log)?;
    existing(&dir, snapshot)?;
    if !confirmed {
        return Err(Error::new(
            super::ErrorKind::NeedsConfirmation,
            format!("deleting snapshot '{snapshot}' of '{name}' removes that saved state (a backup is kept)"),
        ));
    }
    let before = stop_if_running(env, name, &dir, log)?;
    let quick = snapshot != QUICK_BOOT && runtime::quick_boot_ready(&dir);
    let result = protected(env, name, &dir, Operation::SnapshotDelete, |txn| {
        for entry in backup::entries(&dir)?.iter().filter(|e| e.ends_with(".qcow2")) {
            let disk = dir.join(entry);
            if has_tag(&qemu_img(env, &["snapshot", "-l"], &disk)?, snapshot) {
                txn.step()?;
                qemu_img(env, &["snapshot", "-d", snapshot], &disk)?;
            }
        }
        txn.step()?;
        std::fs::remove_dir_all(dir.join("snapshots").join(snapshot))?;
        // Removing another snapshot leaves quick boot as safe as before.
        if quick {
            runtime::write_marker(&dir)?;
        } else {
            txn.remove_file(&dir.join(runtime::MARKER))?;
        }
        Ok(())
    });
    if result.as_ref().is_err_and(|e| e.dirty) {
        return result;
    }
    let started = start_again(env, name, before, log);
    result?;
    started.map_err(|e| Error::failed(format!("the snapshot is deleted, but '{name}' did not start again: {e}")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn qemu_img_listing() {
        let out = "Snapshot list:\nID        TAG               VM SIZE\n1         default_boot      0 B\n2         one               0 B";
        assert!(super::has_tag(out, "one"));
        assert!(!super::has_tag(out, "on"));
    }
}
