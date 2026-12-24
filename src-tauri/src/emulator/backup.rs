//! Backups of AVD data, and the undo journal every destructive operation runs
//! through: whatever a `Txn` did is undone unless it is committed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::process;
use super::runtime::{self, ORIGINALS};
use super::{avd, images, lifecycle, sdk::Env, Backup, Error, ErrorKind, Log, Result};

/// Inside the AVD home, so moving data here is instant.
pub const ROOT: &str = ".scrcpy-emu-backups";
/// Copies are staged under this name, so a half copy never looks like an AVD.
pub const TEMP: &str = ".scrcpy-emu-tmp-";
/// Identifies one AVD across renames, so a backup never lands in another one.
pub const ID_FILE: &str = "scrcpy-emu-id";

/// Everything in an AVD folder that holds what the guest wrote.
pub fn is_state(name: &str) -> bool {
    // shortcut: the base `sdcard.img` is kept; its writes go to the qcow2
    // overlay unless the AVD was configured without one.
    name.ends_with(".qcow2")
        || [
            "userdata-qemu.img",
            "cache.img",
            "encryptionkey.img",
            "snapshots",
            "scrcpy-emu.json",
            ORIGINALS,
        ]
        .contains(&name)
}

pub fn entries(dir: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let name = entry?.file_name();
        names.push(name.into_string().map_err(|n| Error::failed(format!("unsupported file name {n:?}")))?);
    }
    names.sort();
    Ok(names)
}

pub fn state_entries(dir: &Path) -> Result<Vec<String>> {
    Ok(entries(dir)?.into_iter().filter(|n| is_state(n)).collect())
}

fn is_link(path: &Path) -> bool {
    // Also true for Windows junctions.
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Refuses a tree that contains a link or junction anywhere.
pub fn no_links(path: &Path) -> Result<()> {
    if is_link(path) {
        return Err(Error::new(
            ErrorKind::Refused,
            format!("{} is a link; refusing to touch it", path.display()),
        ));
    }
    if path.is_dir() {
        for name in entries(path)? {
            no_links(&path.join(name))?;
        }
    }
    Ok(())
}

/// Whether `path` is an ordinary entry directly inside `parent`.
pub fn directly_inside(path: &Path, parent: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    !is_link(path)
        && path.file_name().is_some()
        && path.parent().and_then(real).is_some_and(|p| Some(p) == real(parent))
}

/// The only kind of folder that may be renamed, deleted or wiped.
pub fn guard(env: &Env, dir: &Path) -> Result<()> {
    if dir.extension().is_none_or(|e| e != "avd")
        || !dir.join("config.ini").is_file()
        || !directly_inside(dir, &env.avd_home)
    {
        return Err(Error::new(
            ErrorKind::Refused,
            format!(
                "{} is not a plain .avd folder directly inside {}",
                dir.display(),
                env.avd_home.display()
            ),
        ));
    }
    no_links(dir)
}

pub fn size(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => entries(path).unwrap_or_default().iter().map(|n| size(&path.join(n))).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

pub fn ensure_space(at: &Path, bytes: u64) -> Result<()> {
    let at = std::path::absolute(at)?;
    let disks = sysinfo::Disks::new_with_refreshed_list().map_err(|e| Error::failed(e.to_string()))?;
    let free = disks
        .iter()
        .filter(|d| at.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space());
    // shortcut: an unrecognised mount (network share) is not checked.
    match free {
        Some(free) if free < bytes + (1 << 30) => Err(Error::failed(format!(
            "not enough free disk space: {} MB needed, {} MB free",
            (bytes >> 20) + 1024,
            free >> 20
        ))),
        _ => Ok(()),
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(from, to)?;
        // The quick boot marker compares modification times.
        let modified = std::fs::metadata(from)?.modified()?;
        std::fs::OpenOptions::new().write(true).open(to)?.set_modified(modified)?;
    }
    Ok(())
}

fn remove_tree(path: &Path) -> std::io::Result<()> {
    if path.is_dir() && !is_link(path) {
        std::fs::remove_dir_all(path)
    } else if path.exists() {
        std::fs::remove_file(path)
    } else {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod inject {
    use std::cell::Cell;
    thread_local!(pub static FAIL_IN: Cell<usize> = const { Cell::new(usize::MAX) });
}

type End = Box<dyn Fn() -> Result<()>>;

enum Undo {
    Move { from: PathBuf, to: PathBuf },
    Remove(PathBuf),
    /// Bytes and modification time, which the quick boot marker compares.
    Content(PathBuf, Vec<u8>, SystemTime),
    /// Something outside the journal changed the disks: put the copies back,
    /// once `end` confirms that nothing has them open.
    State { dir: PathBuf, saved: PathBuf, end: End },
}

#[derive(Default)]
pub struct Txn {
    undo: Vec<Undo>,
    backups: Vec<PathBuf>,
    committed: bool,
}

impl Txn {
    /// Commits what `work` did, or undoes it. A failure to undo is part of the
    /// error.
    pub fn run<T>(work: impl FnOnce(&mut Txn) -> Result<T>) -> Result<T> {
        let mut txn = Txn::default();
        match work(&mut txn) {
            Ok(value) => {
                txn.committed = true;
                Ok(value)
            }
            Err(mut error) => {
                let failed = txn.rollback();
                if !failed.is_empty() {
                    error.dirty = true;
                    error.message = format!(
                        "{}. UNDOING IT ALSO FAILED ({}). {}",
                        error.message,
                        failed.join("; "),
                        txn.advice()
                    );
                }
                Err(error)
            }
        }
    }

    fn advice(&self) -> String {
        let backups: Vec<String> = self
            .backups
            .iter()
            .filter(|b| b.join("manifest.json").is_file())
            .map(|b| {
                let id = b.file_name().unwrap_or_default().to_string_lossy();
                format!("'{id}' ({})", b.display())
            })
            .collect();
        if backups.is_empty() {
            "Nothing was deleted: check the paths named above by hand.".into()
        } else {
            format!(
                "Your data is kept in backup {}. Do not start the emulator: close whatever is using its files, then run `backup restore <id>` or use Restore in the Backups list.",
                backups.join(" and ")
            )
        }
    }

    pub fn step(&self) -> Result<()> {
        #[cfg(test)]
        {
            let left = inject::FAIL_IN.get();
            inject::FAIL_IN.set(left.wrapping_sub(1));
            if left == 0 {
                return Err(Error::failed("injected failure"));
            }
        }
        Ok(())
    }

    pub fn mv(&mut self, from: &Path, to: &Path) -> Result<()> {
        self.step()?;
        std::fs::rename(from, to)
            .map_err(|e| Error::failed(format!("cannot move {}: {e}", from.display())))?;
        self.undo.push(Undo::Move { from: from.into(), to: to.into() });
        Ok(())
    }

    /// `to` must not exist yet.
    pub fn copy(&mut self, from: &Path, to: &Path) -> Result<()> {
        self.step()?;
        self.undo.push(Undo::Remove(to.into()));
        copy_tree(from, to).map_err(|e| Error::failed(format!("cannot copy {}: {e}", from.display())))
    }

    pub fn dir(&mut self, path: &Path) -> Result<()> {
        self.step()?;
        std::fs::create_dir(path)?;
        self.undo.push(Undo::Remove(path.into()));
        Ok(())
    }

    fn remember(&mut self, path: &Path) -> Result<()> {
        self.undo.push(match std::fs::read(path) {
            Ok(bytes) => Undo::Content(path.into(), bytes, std::fs::metadata(path)?.modified()?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Undo::Remove(path.into()),
            Err(e) => return Err(e.into()),
        });
        Ok(())
    }

    pub fn write(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        self.step()?;
        self.remember(path)?;
        Ok(std::fs::write(path, bytes)?)
    }

    /// `write` that never leaves half a file behind.
    fn replace(&mut self, path: &Path, bytes: &[u8]) -> Result<()> {
        self.step()?;
        self.remember(path)?;
        Ok(atomic(path, bytes)?)
    }

    pub fn remove_file(&mut self, path: &Path) -> Result<()> {
        self.step()?;
        if path.is_file() {
            self.remember(path)?;
            std::fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Call before letting another program change the disks of `dir`, whose
    /// state entries are already copied into `saved`.
    pub fn protect_state(&mut self, dir: &Path, saved: &Path, end: impl Fn() -> Result<()> + 'static) {
        self.undo.push(Undo::State { dir: dir.into(), saved: saved.into(), end: Box::new(end) });
    }

    /// What could not be undone.
    fn rollback(&mut self) -> Vec<String> {
        let mut failed = Vec::new();
        while let Some(undo) = self.undo.pop() {
            let (path, result) = match undo {
                Undo::Move { from, to } => (to.clone(), std::fs::rename(to, from)),
                // After a failed undo nothing is deleted: it may be the last copy.
                Undo::Remove(_) if !failed.is_empty() => continue,
                Undo::Remove(path) => (path.clone(), remove_tree(&path)),
                Undo::Content(path, bytes, modified) => (
                    path.clone(),
                    std::fs::write(&path, bytes).and_then(|()| {
                        std::fs::OpenOptions::new().write(true).open(&path)?.set_modified(modified)
                    }),
                ),
                Undo::State { dir, saved, end } => (
                    dir.clone(),
                    end()
                        .map_err(|e| std::io::Error::other(e.message))
                        .and_then(|()| restore_state(&dir, &saved)),
                ),
            };
            if let Err(e) = result {
                failed.push(format!("{}: {e}", path.display()));
            }
        }
        failed
    }
}

fn restore_state(dir: &Path, saved: &Path) -> std::io::Result<()> {
    let failed = |e: Error| std::io::Error::other(e.message);
    // Read the copies first: without them nothing may be removed.
    let copies = state_entries(saved).map_err(failed)?;
    for name in state_entries(dir).map_err(failed)? {
        remove_tree(&dir.join(name))?;
    }
    for name in copies {
        copy_tree(&saved.join(&name), &dir.join(&name))?;
    }
    Ok(())
}

impl Drop for Txn {
    // Only reached by a panic: `run` handles every error.
    fn drop(&mut self) {
        if !self.committed {
            for failure in self.rollback() {
                eprintln!("[emulator] rollback step failed, backup kept: {failure}");
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    Delete,
    Wipe,
    Edit,
    Image,
    SnapshotRestore,
    SnapshotDelete,
    BackupRestore,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// The whole AVD folder and its `.ini`.
    Folder,
    /// The guest's data, and `config.ini` when the backup holds one.
    State,
    Config,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub avd: String,
    pub avd_id: String,
    pub operation: Operation,
    pub scope: Scope,
    pub created: String,
    /// The AVD and folder names when the backup was made; `avd` follows renames.
    #[serde(default)]
    pub was_name: String,
    #[serde(default)]
    pub was_folder: String,
    /// Its data is moved in rather than copied, so it counts from the first move.
    #[serde(default)]
    pub moves: bool,
    /// All of it is in `files/`.
    #[serde(default = "yes")]
    pub complete: bool,
    /// Quick boot was safe when the backup was made.
    #[serde(default)]
    pub quick: bool,
}

fn yes() -> bool {
    true
}

impl Manifest {
    /// A half copy is not a backup; a half move holds data found nowhere else.
    fn usable(&self) -> bool {
        self.complete || self.moves
    }
}

fn unique() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()) ^ u128::from(std::process::id()) << 96
}

fn avd_id(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join(ID_FILE)).ok().map(|s| s.trim().to_string())
}

fn root(env: &Env) -> Result<PathBuf> {
    let root = env.avd_home.join(ROOT);
    if is_link(&root) {
        return Err(Error::new(ErrorKind::Refused, format!("{} is a link", root.display())));
    }
    Ok(root)
}

/// Opens a new backup of `name` and returns its folder. The caller fills
/// `files/` and then calls `seal`; `config.ini` is already in it unless the
/// whole folder is what gets saved.
pub fn begin(
    txn: &mut Txn,
    env: &Env,
    name: &str,
    dir: &Path,
    operation: Operation,
    scope: Scope,
    moves: bool,
) -> Result<PathBuf> {
    let quick = runtime::quick_boot_ready(dir);
    let id_of_avd = match avd_id(dir) {
        Some(id) => id,
        None => {
            let id = format!("{:x}", unique());
            txn.write(&dir.join(ID_FILE), id.as_bytes())?;
            id
        }
    };
    let root = root(env)?;
    if !root.is_dir() {
        txn.dir(&root)?;
    }
    let now = chrono::Utc::now();
    let id = format!("{name}-{}-{:x}", now.format("%Y%m%d-%H%M%S"), unique() as u32);
    let backup = root.join(&id);
    txn.dir(&backup)?;
    txn.dir(&backup.join("files"))?;
    if scope != Scope::Folder {
        txn.copy(&dir.join("config.ini"), &backup.join("files").join("config.ini"))?;
    }
    let manifest = Manifest {
        id,
        avd: name.into(),
        avd_id: id_of_avd,
        operation,
        scope,
        created: now.to_rfc3339(),
        was_name: name.into(),
        was_folder: dir.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        moves,
        complete: false,
        quick,
    };
    write_manifest(txn, &backup, &manifest)?;
    txn.backups.push(backup.clone());
    Ok(backup)
}

/// Marks the backup as holding everything. Not journaled: it stays true if the
/// operation fails, and a rollback that succeeds removes the whole backup.
pub fn seal(txn: &mut Txn, backup: &Path) -> Result<()> {
    txn.step()?;
    let mut manifest = read_manifest(backup).ok_or_else(|| Error::failed("the backup manifest is gone"))?;
    manifest.complete = true;
    Ok(atomic(&backup.join("manifest.json"), &to_json(&manifest)?)?)
}

fn read_manifest(backup: &Path) -> Option<Manifest> {
    serde_json::from_slice(&std::fs::read(backup.join("manifest.json")).ok()?).ok()
}

fn to_json(manifest: &Manifest) -> Result<Vec<u8>> {
    serde_json::to_vec_pretty(manifest).map_err(|e| Error::failed(e.to_string()))
}

fn write_manifest(txn: &mut Txn, backup: &Path, manifest: &Manifest) -> Result<()> {
    txn.replace(&backup.join("manifest.json"), &to_json(manifest)?)
}

/// Never leaves half a file behind.
fn atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes)?;
    std::fs::rename(temp, path)
}

/// A manifest is untrusted input: every name taken from it is validated.
fn load(env: &Env, id: &str) -> Result<(PathBuf, Manifest)> {
    avd::validate_name(id).map_err(|_| Error::usage(format!("invalid backup id '{id}'")))?;
    let root = root(env)?;
    let dir = root.join(id);
    if !dir.is_dir() || !directly_inside(&dir, &root) {
        return Err(Error::usage(format!("no backup '{id}'")));
    }
    let manifest = read_manifest(&dir)
        .ok_or_else(|| Error::failed(format!("backup '{id}' has no readable manifest")))?;
    let was = [&manifest.was_name, &manifest.was_folder];
    if manifest.id != id
        || avd::validate_name(&manifest.avd).is_err()
        || was.iter().any(|n| !n.is_empty() && avd::validate_name(n).is_err())
    {
        return Err(Error::new(ErrorKind::Refused, format!("the manifest of backup '{id}' is not valid")));
    }
    Ok((dir, manifest))
}

fn manifests(env: &Env) -> Vec<(PathBuf, Manifest)> {
    let Ok(root) = root(env) else { return Vec::new() };
    let ids = entries(&root).unwrap_or_default();
    ids.iter().filter_map(|id| load(env, id).ok()).collect()
}

/// Newest first; `name` narrows the list to one AVD.
pub fn list(env: &Env, name: Option<&str>) -> Vec<Backup> {
    let mut out: Vec<Backup> = manifests(env)
        .into_iter()
        .filter(|(_, m)| m.usable() && name.is_none_or(|n| m.avd == n))
        .map(|(dir, m)| Backup {
            id: m.id,
            avd: m.avd,
            operation: m.operation,
            created: m.created,
            size_mb: size(&dir) >> 20,
        })
        .collect();
    out.sort_by(|a, b| b.created.cmp(&a.created));
    out
}

/// What interrupted operations left behind, for the user to see. Nothing here
/// is ever removed automatically.
pub fn leftovers(env: &Env) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(root) = root(env) else { return out };
    for id in entries(&root).unwrap_or_default() {
        let path = root.join(&id);
        match load(env, &id) {
            Ok((_, m)) if m.complete => {}
            Ok((_, m)) if m.moves => out.push(format!(
                "an operation on '{}' was interrupted (or is still running); its data is in backup '{id}' ({}): restore it",
                m.avd,
                path.display()
            )),
            _ => out.push(format!("incomplete or unreadable backup, not usable: {}", path.display())),
        }
    }
    for name in entries(&env.avd_home).unwrap_or_default() {
        if name.starts_with(TEMP) {
            out.push(format!("leftover of an interrupted copy: {}", env.avd_home.join(name).display()));
        }
    }
    out
}

/// Keeps the backups of a renamed AVD attached to it.
pub fn follow_rename(txn: &mut Txn, env: &Env, dir: &Path, old: &str, new: &str) -> Result<()> {
    let Some(id) = avd_id(dir) else { return Ok(()) };
    for (backup, mut manifest) in manifests(env) {
        if manifest.avd == old && manifest.avd_id == id {
            manifest.avd = new.into();
            write_manifest(txn, &backup, &manifest)?;
        }
    }
    Ok(())
}

pub fn delete(env: &Env, id: &str, confirmed: bool, log: Log) -> Result<()> {
    let (dir, manifest) = load(env, id)?;
    // A restore of this backup may be reading it.
    let _lock = runtime::lock_avd(&env.avd_home.join(format!("{}.avd", manifest.avd)), log)?;
    if !confirmed {
        return Err(Error::new(
            ErrorKind::NeedsConfirmation,
            format!(
                "deleting backup '{id}' permanently loses the saved data of '{}' from {}",
                manifest.avd, manifest.created
            ),
        ));
    }
    no_links(&dir)?;
    Ok(std::fs::remove_dir_all(dir)?)
}

/// `android-35` from the image path of a `config.ini`.
fn api_of(config: &HashMap<String, String>) -> String {
    let sysdir = config.get("image.sysdir.1").map(|s| s.replace('\\', "/"));
    sysdir.and_then(|s| s.split('/').nth(1).map(String::from)).unwrap_or_default()
}

fn slashed(value: Option<&String>) -> String {
    value.map(|v| v.replace('\\', "/").trim_matches('/').to_string()).unwrap_or_default()
}

fn refused(message: String) -> Error {
    Error::new(ErrorKind::Refused, message)
}

/// The backup's data must fit the system image it would run with.
fn check_fits(env: &Env, scope: Scope, saved: &Path, current: &Path) -> Result<()> {
    let saved = avd::read_ini(saved).ok_or_else(|| Error::failed("the backup holds no config.ini"))?;
    if scope == Scope::Config {
        let now = avd::read_ini(current).unwrap_or_default();
        for key in ["image.sysdir.1", "disk.dataPartition.size"] {
            if slashed(saved.get(key)) != slashed(now.get(key)) {
                return Err(refused(format!(
                    "this backup holds settings only, with {key}={}; the AVD now has {} and its data belongs to that. Change it with edit instead",
                    slashed(saved.get(key)),
                    slashed(now.get(key))
                )));
            }
        }
        return Ok(());
    }
    let sysdir = slashed(saved.get("image.sysdir.1"));
    let installed = env.sdk.as_ref().is_some_and(|sdk| images::read(&sdk.join(&sysdir), &sysdir).is_some());
    if !installed {
        return Err(refused(format!("this backup needs the system image '{sysdir}', which is not installed")));
    }
    Ok(())
}

/// Puts a backup back. What it replaces is backed up first.
pub fn restore(env: &Env, id: &str, confirmed: bool, log: Log) -> Result<()> {
    let (backup, manifest) = load(env, id)?;
    if !manifest.usable() {
        return Err(Error::usage(format!("backup '{id}' was interrupted while copying and is not usable")));
    }
    let name = manifest.avd.as_str();
    let scope = manifest.scope;
    let target = env.avd_home.join(format!("{name}.avd"));
    let dir = runtime::find_avd(env, name).map_or_else(|_| target.clone(), |a| PathBuf::from(a.path));
    let _locks = runtime::lock_two(&dir, &target, log)?;
    if process::exists(env, name) {
        return Err(Error::usage(format!("'{name}' is running: stop it first")));
    }
    if manifest.was_name.is_empty() || manifest.was_folder.is_empty() {
        return Err(refused(format!(
            "backup '{id}' was made by an earlier build that did not record its configuration, so it cannot be shown to match; its files are in {}",
            backup.display()
        )));
    }
    let ini = env.avd_home.join(format!("{name}.ini"));
    let files = backup.join("files");
    let confirm = || {
        if confirmed {
            return Ok(());
        }
        Err(Error::new(
            ErrorKind::NeedsConfirmation,
            format!(
                "restoring replaces the current data and settings of '{name}' with those of {} (the current ones are backed up)",
                manifest.created
            ),
        ))
    };
    no_links(&backup)?;

    if scope == Scope::Folder && !files.join("avd").is_dir() {
        // A delete that stopped after moving the .ini: the folder never left.
        if manifest.complete || ini.exists() || avd_id(&target).as_deref() != Some(manifest.avd_id.as_str()) {
            return Err(Error::failed(format!("backup '{id}' is incomplete")));
        }
        confirm()?;
        let api = api_of(&avd::read_ini(&target.join("config.ini")).unwrap_or_default());
        return Txn::run(|txn| txn.write(&ini, ini_text(&target, &api).as_bytes()));
    }
    let saved_config = match scope {
        Scope::Folder => files.join("avd").join("config.ini"),
        _ => files.join("config.ini"),
    };
    if scope == Scope::Folder {
        if ini.exists() || target.exists() {
            return Err(refused(format!("an AVD named '{name}' already exists")));
        }
        if !saved_config.is_file() {
            return Err(Error::failed(format!("backup '{id}' is incomplete")));
        }
    } else {
        if !dir.is_dir() {
            return Err(Error::usage(format!("'{name}' does not exist: restore its delete backup first")));
        }
        guard(env, &dir)?;
        if avd_id(&dir).as_deref() != Some(manifest.avd_id.as_str()) {
            return Err(refused(format!("'{name}' is now a different AVD than the one this backup was made of")));
        }
        if let Some(bad) = entries(&files)?.iter().find(|n| *n != "config.ini" && !is_state(n)) {
            return Err(refused(format!("backup '{id}' holds an unexpected '{bad}'")));
        }
        check_fits(env, scope, &saved_config, &dir.join("config.ini"))?;
    }
    confirm()?;
    ensure_space(&env.avd_home, size(&files))?;

    let stage = env.avd_home.join(format!("{TEMP}{name}-{}", std::process::id()));
    let was = Path::new(&manifest.was_folder);
    // A half-finished backup holds only what had been moved when it stopped, so
    // the rest stays; which snapshot then matches the disks is unknown.
    let quick = manifest.quick && manifest.complete;
    Txn::run(|txn| {
        if scope == Scope::Folder {
            txn.copy(&files.join("avd"), &stage)?;
            txn.mv(&stage, &target)?;
            lifecycle::relocate(txn, &target, was, &manifest.was_name, name)?;
            lifecycle::restamp(txn, &target, quick)?;
            let api = api_of(&avd::read_ini(&target.join("config.ini")).unwrap_or_default());
            return txn.write(&ini, ini_text(&target, &api).as_bytes());
        }
        let saved: Vec<String> = entries(&files)?.into_iter().filter(|n| is_state(n)).collect();
        if scope == Scope::State {
            // Copied first, so the AVD is untouched while the long part runs.
            txn.dir(&stage)?;
            for entry in &saved {
                txn.copy(&files.join(entry), &stage.join(entry))?;
            }
        }
        let current = begin(txn, env, name, &dir, Operation::BackupRestore, scope, scope == Scope::State)?;
        if scope == Scope::State {
            for entry in state_entries(&dir)? {
                if manifest.complete || saved.contains(&entry) {
                    txn.mv(&dir.join(&entry), &current.join("files").join(&entry))?;
                }
            }
        }
        seal(txn, &current)?;
        if scope == Scope::State {
            for entry in &saved {
                txn.mv(&stage.join(entry), &dir.join(entry))?;
            }
        }
        txn.write(&dir.join("config.ini"), &std::fs::read(&saved_config)?)?;
        lifecycle::relocate(txn, &dir, was, &manifest.was_name, name)?;
        if scope == Scope::State {
            lifecycle::restamp(txn, &dir, quick)?;
            let api = api_of(&avd::read_ini(&dir.join("config.ini")).unwrap_or_default());
            txn.write(&ini, ini_text(&dir, &api).as_bytes())?;
        }
        Ok(())
    })?;
    // Empty by now.
    let _ = std::fs::remove_dir(&stage);
    Ok(())
}

/// The content of `<avd home>/<name>.ini`.
pub fn ini_text(dir: &Path, api: &str) -> String {
    let folder = dir.file_name().unwrap_or_default().to_string_lossy();
    let separator = std::path::MAIN_SEPARATOR;
    let target = if api.is_empty() { String::new() } else { format!("target={api}\n") };
    format!(
        "avd.ini.encoding=UTF-8\npath={}\npath.rel=avd{separator}{folder}\n{target}",
        dir.display()
    )
}
