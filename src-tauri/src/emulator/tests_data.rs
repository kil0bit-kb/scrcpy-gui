//! Every operation that changes AVD data, against a fake SDK and AVD home.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::backup::{self, inject, Operation, Scope, Txn};
use super::testutil::temp_dir;
use super::{lifecycle, runtime, sdk::Env, snapshot, Config, ErrorKind, Result};

const NEW: &str = "system-images;android-35;google_apis;x86_64";
const OLD: &str = "system-images;android-24;default;x86";

fn quiet(_: &str) {}

fn put(path: PathBuf, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// An AVD `one` with user data, a quick boot snapshot and a named one.
fn fixture() -> (PathBuf, Env, PathBuf) {
    let root = temp_dir("data");
    let sdk = root.join("sdk");
    for image in [NEW, OLD] {
        let dir = image.split(';').fold(sdk.clone(), |d, p| d.join(p));
        put(dir.join("system.img"), "image");
    }
    let env = Env { sdk: Some(sdk), avd_home: root.join("home") };
    lifecycle::create(&env, "one", NEW, &Config::default(), &quiet).unwrap();
    let dir = env.avd_home.join("one.avd");
    for file in ["userdata-qemu.img", "userdata-qemu.img.qcow2", "cache.img", "encryptionkey.img", "keep.txt"] {
        put(dir.join(file), file);
    }
    for snapshot in ["default_boot", "mine"] {
        put(dir.join("snapshots").join(snapshot).join("snapshot.pb"), snapshot);
    }
    put(dir.join(runtime::ORIGINALS), "{}");
    put(dir.join("hardware-qemu.ini"), &format!("disk.cachePartition.path = {}\n", dir.join("cache.img").display()));
    runtime::write_marker(&dir).unwrap();
    assert!(runtime::quick_boot_ready(&dir));
    (root, env, dir)
}

fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let bytes = if path.is_dir() {
                pending.push(path.clone());
                None
            } else {
                Some(std::fs::read(&path).unwrap())
            };
            out.insert(path.strip_prefix(root).unwrap().to_path_buf(), bytes);
        }
    }
    out
}

/// Fails the operation at each of its steps in turn; the AVD home must be left
/// byte for byte as it was.
fn survives_failure(label: &str, prepare: impl Fn(&Env), operation: impl Fn(&Env) -> Result<()>) {
    for step in 0.. {
        let (root, env, _) = fixture();
        prepare(&env);
        let before = tree(&env.avd_home);
        inject::FAIL_IN.set(step);
        let result = operation(&env);
        inject::FAIL_IN.set(usize::MAX);
        let after = tree(&env.avd_home);
        std::fs::remove_dir_all(root).unwrap();
        match result {
            Ok(()) => {
                assert!(step > 0 && before != after, "{label}: nothing was injected or changed");
                return;
            }
            Err(e) => {
                assert_eq!(e.message, "injected failure", "{label} step {step}");
                assert_eq!(before, after, "{label} step {step}");
            }
        }
    }
}

fn storage(mb: u64) -> Config {
    Config { storage_mb: Some(mb), ..Default::default() }
}

#[test]
fn a_failure_at_any_step_changes_nothing() {
    let none = |_: &Env| {};
    survives_failure("create", none, |e| lifecycle::create(e, "two", OLD, &Config::default(), &quiet).map(drop));
    survives_failure("rename", none, |e| lifecycle::rename(e, "one", "two", &quiet).map(drop));
    survives_failure("rename with a backup", |e| drop(lifecycle::wipe(e, "one", true, &quiet).unwrap()), |e| {
        lifecycle::rename(e, "one", "two", &quiet).map(drop)
    });
    survives_failure("clone", none, |e| lifecycle::clone(e, "one", "two", &quiet).map(drop));
    survives_failure("delete", none, |e| lifecycle::delete(e, "one", true, &quiet).map(drop));
    survives_failure("wipe", none, |e| lifecycle::wipe(e, "one", true, &quiet).map(drop));
    survives_failure("edit", none, |e| {
        lifecycle::edit(e, "one", &Config { ram_mb: Some(1024), ..Default::default() }, None, false, &quiet)
    });
    survives_failure("edit storage", none, |e| lifecycle::edit(e, "one", &storage(8192), None, true, &quiet));
    survives_failure("edit image", none, |e| {
        lifecycle::edit(e, "one", &Config::default(), Some(OLD), true, &quiet)
    });
    let deleted = |e: &Env| drop(lifecycle::delete(e, "one", true, &quiet).unwrap());
    survives_failure("restore of a delete", deleted, |e| {
        backup::restore(e, &backup::list(e, None)[0].id, true, &quiet)
    });
    let wiped = |e: &Env| drop(lifecycle::wipe(e, "one", true, &quiet).unwrap());
    survives_failure("restore of a wipe", wiped, |e| {
        backup::restore(e, &backup::list(e, None)[0].id, true, &quiet)
    });
}

/// Snapshot restore and delete let the emulator tools change the disks; this is
/// the protection around that.
#[test]
fn disks_changed_by_a_tool_are_put_back() {
    let (root, env, dir) = fixture();
    let before = tree(&env.avd_home);
    let error = change_disks(&env, &dir, || Ok(()));
    assert!(!error.dirty);
    assert_eq!(before, tree(&env.avd_home));
    assert!(runtime::quick_boot_ready(&dir));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn without_confirmation_nothing_changes() {
    let (root, env, _) = fixture();
    let before = tree(&env.avd_home);
    let asks = [
        lifecycle::delete(&env, "one", false, &quiet).map(drop),
        lifecycle::wipe(&env, "one", false, &quiet).map(drop),
        lifecycle::edit(&env, "one", &storage(8192), None, false, &quiet),
        lifecycle::edit(&env, "one", &storage(4096), None, false, &quiet),
        lifecycle::edit(&env, "one", &Config::default(), Some(OLD), false, &quiet),
        snapshot::restore(&env, "one", "mine", false, &quiet),
        snapshot::delete(&env, "one", "mine", false, &quiet),
    ];
    for result in asks {
        assert_eq!(result.unwrap_err().kind, ErrorKind::NeedsConfirmation);
    }
    assert_eq!(before, tree(&env.avd_home));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn delete_wipe_and_edit_can_be_undone_and_rename_keeps_the_backups() {
    let (root, env, dir) = fixture();
    let original = tree(&dir);
    lifecycle::wipe(&env, "one", true, &quiet).unwrap();
    for gone in ["userdata-qemu.img", "userdata-qemu.img.qcow2", "snapshots", "scrcpy-emu.json", runtime::ORIGINALS] {
        assert!(!dir.join(gone).exists(), "{gone}");
    }
    assert!(dir.join("config.ini").is_file() && dir.join("keep.txt").is_file());

    lifecycle::rename(&env, "one", "two", &quiet).unwrap();
    let backups = backup::list(&env, Some("two"));
    assert_eq!(backups.len(), 1);
    backup::restore(&env, &backups[0].id, true, &quiet).unwrap();
    let renamed = env.avd_home.join("two.avd");
    let hardware = std::fs::read_to_string(renamed.join("hardware-qemu.ini")).unwrap();
    assert!(hardware.contains("two.avd") && !hardware.contains("one.avd"), "{hardware}");
    for file in ["userdata-qemu.img.qcow2", "snapshots/mine/snapshot.pb"] {
        assert_eq!(std::fs::read(renamed.join(file)).unwrap(), original[Path::new(file)].clone().unwrap());
    }

    let id = lifecycle::delete(&env, "two", true, &quiet).unwrap();
    assert!(!renamed.exists() && !env.avd_home.join("two.ini").exists());
    assert!(super::avd::scan_disk(&env).0.is_empty(), "backups must not appear as AVDs");
    backup::restore(&env, &id, true, &quiet).unwrap();
    assert_eq!(super::avd::scan_disk(&env).0.len(), 1);
    assert_eq!(std::fs::read(renamed.join("userdata-qemu.img")).unwrap(), b"userdata-qemu.img");

    // A different AVD that took the name does not receive the old one's data.
    let wiped = lifecycle::wipe(&env, "two", true, &quiet).unwrap();
    lifecycle::delete(&env, "two", true, &quiet).unwrap();
    lifecycle::create(&env, "two", NEW, &Config::default(), &quiet).unwrap();
    assert_eq!(backup::restore(&env, &wiped, true, &quiet).unwrap_err().kind, ErrorKind::Refused);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn edit_changes_only_the_given_keys_within_limits() {
    let (root, env, dir) = fixture();
    let read = || std::fs::read_to_string(dir.join("config.ini")).unwrap();
    let before = read();
    let config = Config { ram_mb: Some(1024), gpu: Some("swiftshader_indirect".into()), ..Default::default() };
    lifecycle::edit(&env, "one", &config, None, false, &quiet).unwrap();
    let expected = before
        .replace("hw.ramSize=2048", "hw.ramSize=1024")
        .replace("hw.gpu.mode=auto", "hw.gpu.mode=swiftshader_indirect");
    assert_eq!(read(), expected);
    let bad = [
        Config { ram_mb: Some(511), ..Default::default() },
        Config { cores: Some(0), ..Default::default() },
        Config { cores: Some(10_000), ..Default::default() },
        Config { width: Some(100), ..Default::default() },
        Config { density: Some(2000), ..Default::default() },
        storage(100),
        Config { gpu: Some("auto\nhw.x=1".into()), ..Default::default() },
    ];
    for config in bad {
        let error = lifecycle::edit(&env, "one", &config, None, true, &quiet).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Usage, "{config:?}");
    }
    assert_eq!(read(), expected);
    assert_eq!(lifecycle::set_keys("a=1\r\nb=2\r\n", &[("b", "3".into()), ("c", "4".into())]), "a=1\r\nb=3\r\nc=4\r\n");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn hostile_names_and_manifests_are_refused() {
    let (root, env, dir) = fixture();
    for name in ["..", "a/b", "a\\b", "-x", ".hidden", ""] {
        assert!(lifecycle::create(&env, name, NEW, &Config::default(), &quiet).is_err(), "{name}");
        assert!(lifecycle::rename(&env, "one", name, &quiet).is_err(), "{name}");
        assert!(backup::delete(&env, name, true, &quiet).is_err(), "{name}");
        assert!(snapshot::delete(&env, "one", name, true, &quiet).is_err(), "{name}");
    }
    lifecycle::wipe(&env, "one", true, &quiet).unwrap();
    let id = backup::list(&env, None)[0].id.clone();
    let folder = env.avd_home.join(backup::ROOT).join(&id);
    let manifest = std::fs::read_to_string(folder.join("manifest.json")).unwrap();
    let before = tree(&dir);
    for (from, to) in [("\"avd\": \"one\"", "\"avd\": \"../../x\""), (id.as_str(), "other"), ("\"wipe\"", "\"nope\"")] {
        std::fs::write(folder.join("manifest.json"), manifest.replace(from, to)).unwrap();
        assert!(backup::list(&env, None).is_empty(), "{to}");
        assert!(backup::restore(&env, &id, true, &quiet).is_err(), "{to}");
    }
    std::fs::write(folder.join("manifest.json"), manifest).unwrap();
    put(folder.join("files").join("evil.txt"), "x");
    assert_eq!(backup::restore(&env, &id, true, &quiet).unwrap_err().kind, ErrorKind::Refused);
    assert_eq!(before, tree(&dir));
    std::fs::remove_dir_all(root).unwrap();
}

fn link(target: &Path, at: &Path) {
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([at, target])
            .output()
            .unwrap();
        assert!(made.status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).unwrap();
}

#[test]
fn links_and_junctions_are_never_followed() {
    let (root, env, dir) = fixture();
    let outside = root.join("outside");
    put(outside.join("precious.txt"), "precious");

    let inner = dir.join("snapshots").join("linked");
    link(&outside, &inner);
    for result in [
        lifecycle::delete(&env, "one", true, &quiet).map(drop),
        lifecycle::wipe(&env, "one", true, &quiet).map(drop),
        lifecycle::clone(&env, "one", "two", &quiet).map(drop),
        lifecycle::rename(&env, "one", "two", &quiet).map(drop),
    ] {
        assert_eq!(result.unwrap_err().kind, ErrorKind::Refused);
    }
    std::fs::remove_dir(&inner).or_else(|_| std::fs::remove_file(&inner)).unwrap();

    // The AVD folder itself is a link.
    let moved = root.join("moved.avd");
    std::fs::rename(&dir, &moved).unwrap();
    link(&moved, &dir);
    assert_eq!(lifecycle::delete(&env, "one", true, &quiet).unwrap_err().kind, ErrorKind::Refused);

    // The .ini points outside the AVD home.
    put(env.avd_home.join("far.ini"), &format!("path={}\n", moved.display()));
    assert_eq!(lifecycle::wipe(&env, "far", true, &quiet).unwrap_err().kind, ErrorKind::Refused);
    assert!(moved.join("userdata-qemu.img").is_file() && outside.join("precious.txt").is_file());
    std::fs::remove_dir(&dir).or_else(|_| std::fs::remove_file(&dir)).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

/// A tool changes the disks and then fails; `end` says whether the emulator
/// could be ended.
fn change_disks(env: &Env, dir: &Path, end: fn() -> Result<()>) -> super::Error {
    Txn::run(|txn| {
        let kind = Operation::SnapshotDelete;
        let backup = backup::begin(txn, env, "one", dir, kind, Scope::State, false)?;
        for entry in backup::state_entries(dir)? {
            txn.copy(&dir.join(&entry), &backup.join("files").join(&entry))?;
        }
        backup::seal(txn, &backup)?;
        txn.protect_state(dir, &backup.join("files"), end);
        std::fs::write(dir.join("userdata-qemu.img.qcow2"), "changed")?;
        std::fs::remove_dir_all(dir.join("snapshots").join("mine"))?;
        std::fs::write(dir.join("cache.img.qcow2"), "new")?;
        Err::<(), _>(super::Error::failed("the tool failed"))
    })
    .unwrap_err()
}

#[test]
fn a_running_emulator_stops_the_rollback_and_the_error_says_so() {
    let (root, env, dir) = fixture();
    let error = change_disks(&env, &dir, || Err(super::Error::failed("could not end the emulator")));
    let backup = backup::list(&env, None).remove(0);
    assert!(error.dirty, "{error}");
    for part in ["the tool failed", "UNDOING IT ALSO FAILED", "could not end the emulator", &backup.id] {
        assert!(error.message.contains(part), "{part}: {error}");
    }
    assert_eq!(std::fs::read(dir.join("userdata-qemu.img.qcow2")).unwrap(), b"changed");
    let kept = env.avd_home.join(backup::ROOT).join(&backup.id).join("files");
    assert_eq!(std::fs::read(kept.join("userdata-qemu.img.qcow2")).unwrap(), b"userdata-qemu.img.qcow2");
    std::fs::remove_dir_all(root).unwrap();
}

fn config_of(env: &Env, name: &str) -> String {
    std::fs::read_to_string(env.avd_home.join(format!("{name}.avd")).join("config.ini")).unwrap()
}

fn newest(env: &Env) -> String {
    backup::list(env, None).remove(0).id
}

fn ram(env: &Env, mb: u64) {
    lifecycle::edit(env, "one", &Config { ram_mb: Some(mb), ..Default::default() }, None, false, &quiet).unwrap();
}

fn image(env: &Env, package: &str) {
    lifecycle::edit(env, "one", &Config::default(), Some(package), true, &quiet).unwrap();
}

#[test]
fn a_restore_never_separates_data_from_its_image_or_size() {
    // A settings-only backup from before the image or size change is refused.
    for change in [(|e: &Env| image(e, OLD)) as fn(&Env), |e| {
        lifecycle::edit(e, "one", &storage(8192), None, true, &quiet).unwrap()
    }] {
        let (root, env, _) = fixture();
        ram(&env, 1024);
        let settings_only = newest(&env);
        change(&env);
        let before = tree(&env.avd_home);
        let error = backup::restore(&env, &settings_only, true, &quiet).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Refused, "{error}");
        assert_eq!(before, tree(&env.avd_home));
        std::fs::remove_dir_all(root).unwrap();
    }
    // A data backup brings its image, target and settings with it.
    let (root, env, dir) = fixture();
    let original = config_of(&env, "one");
    lifecycle::wipe(&env, "one", true, &quiet).unwrap();
    let wiped = newest(&env);
    image(&env, OLD);
    backup::restore(&env, &wiped, true, &quiet).unwrap();
    assert_eq!(config_of(&env, "one"), original);
    let ini = std::fs::read_to_string(env.avd_home.join("one.ini")).unwrap();
    assert!(ini.contains("target=android-35"), "{ini}");
    assert!(runtime::quick_boot_ready(&dir));
    // Not installed any more: refused, untouched.
    image(&env, OLD);
    std::fs::remove_dir_all(env.sdk.as_ref().unwrap().join("system-images").join("android-35")).unwrap();
    let before = tree(&env.avd_home);
    assert_eq!(backup::restore(&env, &wiped, true, &quiet).unwrap_err().kind, ErrorKind::Refused);
    assert_eq!(before, tree(&env.avd_home));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_restore_after_renames_uses_the_current_name() {
    let (root, env, _) = fixture();
    // Both backups are made while the AVD is called 'one'.
    lifecycle::wipe(&env, "one", true, &quiet).unwrap();
    let data = newest(&env);
    backup::restore(&env, &data, true, &quiet).unwrap();
    ram(&env, 1024);
    let settings = newest(&env);
    lifecycle::rename(&env, "one", "two", &quiet).unwrap();
    lifecycle::rename(&env, "two", "three", &quiet).unwrap();
    let dir = env.avd_home.join("three.avd");
    let check = |quick: bool| {
        let config = config_of(&env, "three");
        assert!(config.contains("AvdId=three") && config.contains("displayname=three"), "{config}");
        assert_eq!(runtime::quick_boot_ready(&dir), quick);
    };
    backup::restore(&env, &data, true, &quiet).unwrap();
    check(true);
    let hardware = std::fs::read_to_string(dir.join("hardware-qemu.ini")).unwrap();
    assert!(hardware.contains("three.avd") && !hardware.contains("one.avd"), "{hardware}");
    backup::restore(&env, &settings, true, &quiet).unwrap();
    check(false);
    // A deleted AVD comes back with its quick boot.
    backup::restore(&env, &data, true, &quiet).unwrap();
    let deleted = lifecycle::delete(&env, "three", true, &quiet).unwrap();
    backup::restore(&env, &deleted, true, &quiet).unwrap();
    check(true);
    assert!(super::overview(&env).problems.iter().all(|p| !p.contains("interrupted")));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn failures_in_the_other_restores_change_nothing() {
    let renamed = |e: &Env| {
        lifecycle::wipe(e, "one", true, &quiet).unwrap();
        lifecycle::rename(e, "one", "two", &quiet).unwrap();
    };
    survives_failure("restore after rename", renamed, |e| backup::restore(e, &newest(e), true, &quiet));
    survives_failure("restore across images", |e| image(e, OLD), |e| backup::restore(e, &newest(e), true, &quiet));
    survives_failure("restore of settings", |e| ram(e, 1024), |e| backup::restore(e, &newest(e), true, &quiet));
}

/// The process dies: nothing is undone.
fn killed(work: impl FnOnce(&mut Txn)) {
    let mut txn = Txn::default();
    work(&mut txn);
    std::mem::forget(txn);
}

#[test]
fn an_interrupted_copy_is_reported_and_not_offered() {
    let (root, env, dir) = fixture();
    killed(|txn| {
        let kind = Operation::SnapshotDelete;
        let backup = backup::begin(txn, &env, "one", &dir, kind, Scope::State, false).unwrap();
        txn.copy(&dir.join("cache.img"), &backup.join("files").join("cache.img")).unwrap();
    });
    let id = backup::entries(&env.avd_home.join(backup::ROOT)).unwrap().remove(0);
    assert!(backup::list(&env, None).is_empty());
    assert!(backup::restore(&env, &id, true, &quiet).is_err());
    put(env.avd_home.join(format!("{}x", backup::TEMP)).join("f"), "x");
    let problems = super::overview(&env).problems.join("\n");
    assert!(problems.contains(&id) && problems.contains("interrupted copy"), "{problems}");
    assert!(env.avd_home.join(backup::ROOT).join(&id).is_dir());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_interrupted_move_can_be_restored() {
    // A wipe that stopped after two moves, and a delete after each of its two.
    let (root, env, dir) = fixture();
    let original = tree(&dir);
    killed(|txn| {
        let backup = backup::begin(txn, &env, "one", &dir, Operation::Wipe, Scope::State, true).unwrap();
        for entry in ["snapshots", "userdata-qemu.img.qcow2"] {
            txn.mv(&dir.join(entry), &backup.join("files").join(entry)).unwrap();
        }
    });
    let problems = super::overview(&env).problems.join("\n");
    assert!(problems.contains("interrupted") && problems.contains(&newest(&env)), "{problems}");
    backup::restore(&env, &newest(&env), true, &quiet).unwrap();
    let mut after = tree(&dir);
    after.remove(Path::new(backup::ID_FILE));
    let mut expected = original.clone();
    // Cold on purpose: what ran in between is unknown.
    expected.remove(Path::new("scrcpy-emu.json"));
    assert_eq!(after, expected);
    std::fs::remove_dir_all(root).unwrap();

    for moved in [1, 2] {
        let (root, env, dir) = fixture();
        let original = tree(&dir);
        killed(|txn| {
            let backup = backup::begin(txn, &env, "one", &dir, Operation::Delete, Scope::Folder, true).unwrap();
            txn.mv(&env.avd_home.join("one.ini"), &backup.join("avd.ini")).unwrap();
            if moved == 2 {
                txn.mv(&dir, &backup.join("files").join("avd")).unwrap();
            }
        });
        backup::restore(&env, &newest(&env), true, &quiet).unwrap();
        assert_eq!(super::avd::scan_disk(&env).0.len(), 1, "{moved}");
        assert_eq!(tree(&dir)[Path::new("userdata-qemu.img")], original[Path::new("userdata-qemu.img")]);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn a_former_name_finds_the_renamed_avd() {
    use super::avd::{former_names, resolve, NAMES};
    let (root, env, _) = fixture();
    let rename = |a: &str, b: &str| lifecycle::rename(&env, a, b, &quiet).unwrap();
    let dir = |name: &str| env.avd_home.join(format!("{name}.avd"));
    rename("one", "two");
    assert_eq!(resolve(&env, "one").unwrap(), "two");
    assert_eq!(resolve(&env, "none").unwrap(), "none");
    rename("two", "one");
    assert_eq!(former_names(&dir("one")), ["two"]);
    rename("one", "two");
    rename("two", "three");
    assert_eq!(former_names(&dir("three")), ["one", "two"]);

    lifecycle::wipe(&env, "three", true, &quiet).unwrap();
    assert_eq!(resolve(&env, "one").unwrap(), "three");
    lifecycle::clone(&env, "three", "copy", &quiet).unwrap();
    assert!(!dir("copy").join(NAMES).exists());

    lifecycle::create(&env, "one", NEW, &Config::default(), &quiet).unwrap();
    assert_eq!(resolve(&env, "one").unwrap(), "one");
    rename("copy", "other");
    std::fs::write(dir("other").join(NAMES), r#"["two"]"#).unwrap();
    let error = resolve(&env, "two").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Usage);
    assert!(error.message.contains("other") && error.message.contains("three"), "{error}");
    std::fs::write(dir("other").join(NAMES), "not json").unwrap();
    assert_eq!(resolve(&env, "two").unwrap(), "three");
    std::fs::remove_dir_all(root).unwrap();
}
