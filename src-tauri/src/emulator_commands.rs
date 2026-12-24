//! Tauri commands of the emulator manager: thin wrappers over `emulator`.
//! Every command blocks, so each runs on the blocking pool.

use tauri::{AppHandle, Emitter};

use crate::emulator::{
    self, backup, images, lifecycle, runtime, sdk::Env, snapshot, Backup, Config, ErrorKind, Log,
    Overview, Snapshot, StartResult, SystemImage,
};

/// The mark the UI looks for to ask the user and send the command again.
const NEEDS_CONFIRMATION: &str = "needs_confirmation: ";

fn error_text(e: emulator::Error) -> String {
    match e.kind {
        ErrorKind::NeedsConfirmation => format!("{NEEDS_CONFIRMATION}{}", e.message),
        _ => e.message,
    }
}

async fn blocking<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Env, Log) -> emulator::Result<T> + Send + 'static,
) -> Result<T, String> {
    blocking_raw(app, work).await?.map_err(error_text)
}

/// `blocking` keeping the error kind, for the MCP server.
pub(crate) async fn blocking_raw<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Env, Log) -> emulator::Result<T> + Send + 'static,
) -> Result<emulator::Result<T>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let log = |line: &str| {
            let _ = app.emit("scrcpy-log", format!("[EMULATOR] {line}"));
        };
        work(&Env::discover(None, None), &log)
    })
    .await
    .map_err(|e| e.to_string())
}

fn options(cold: bool) -> runtime::StartOptions {
    runtime::StartOptions { cold, ..Default::default() }
}

#[tauri::command]
pub async fn emu_overview(app: AppHandle) -> Result<Overview, String> {
    blocking(app, |env, _| Ok(emulator::overview(env))).await
}

#[tauri::command]
pub async fn emu_start(app: AppHandle, name: String, cold: bool) -> Result<StartResult, String> {
    blocking(app, move |env, log| runtime::start(env, &name, &options(cold), log)).await
}

#[tauri::command]
pub async fn emu_stop(app: AppHandle, name: String) -> Result<(), String> {
    blocking(app, move |env, log| runtime::stop(env, &name, true, log)).await
}

#[tauri::command]
pub async fn emu_restart(app: AppHandle, name: String, cold: bool) -> Result<StartResult, String> {
    blocking(app, move |env, log| runtime::restart(env, &name, &options(cold), log)).await
}

#[tauri::command]
pub async fn emu_optimize(app: AppHandle, name: String, on: bool) -> Result<(), String> {
    blocking(app, move |env, log| runtime::optimize(env, &name, on, &[], &[], log)).await
}

#[tauri::command]
pub async fn emu_create(app: AppHandle, name: String, image: String, config: Config) -> Result<(), String> {
    blocking(app, move |env, log| lifecycle::create(env, &name, &image, &config, log).map(|_| ())).await
}

#[tauri::command]
pub async fn emu_rename(app: AppHandle, name: String, new_name: String) -> Result<(), String> {
    blocking(app, move |env, log| lifecycle::rename(env, &name, &new_name, log).map(|_| ())).await
}

#[tauri::command]
pub async fn emu_clone(app: AppHandle, name: String, new_name: String) -> Result<(), String> {
    blocking(app, move |env, log| lifecycle::clone(env, &name, &new_name, log).map(|_| ())).await
}

// The dialog has confirmed the destructive commands below.

#[tauri::command]
pub async fn emu_delete(app: AppHandle, name: String) -> Result<(), String> {
    blocking(app, move |env, log| lifecycle::delete(env, &name, true, log).map(|_| ())).await
}

#[tauri::command]
pub async fn emu_wipe(app: AppHandle, name: String) -> Result<(), String> {
    blocking(app, move |env, log| lifecycle::wipe(env, &name, true, log).map(|_| ())).await
}

#[tauri::command]
pub async fn emu_edit(
    app: AppHandle,
    name: String,
    config: Config,
    image: Option<String>,
    confirmed: bool,
) -> Result<(), String> {
    blocking(app, move |env, log| lifecycle::edit(env, &name, &config, image.as_deref(), confirmed, log)).await
}

#[tauri::command]
pub async fn emu_snapshots(app: AppHandle, name: String) -> Result<Vec<Snapshot>, String> {
    blocking(app, move |env, _| snapshot::list(env, &name)).await
}

#[tauri::command]
pub async fn emu_snapshot_save(app: AppHandle, name: String, snapshot: String) -> Result<(), String> {
    blocking(app, move |env, log| snapshot::save(env, &name, &snapshot, log)).await
}

#[tauri::command]
pub async fn emu_snapshot_restore(app: AppHandle, name: String, snapshot: String) -> Result<(), String> {
    blocking(app, move |env, log| snapshot::restore(env, &name, &snapshot, true, log)).await
}

#[tauri::command]
pub async fn emu_snapshot_delete(app: AppHandle, name: String, snapshot: String) -> Result<(), String> {
    blocking(app, move |env, log| snapshot::delete(env, &name, &snapshot, true, log)).await
}

#[tauri::command]
pub async fn emu_backups(app: AppHandle) -> Result<Vec<Backup>, String> {
    blocking(app, |env, _| Ok(backup::list(env, None))).await
}

#[tauri::command]
pub async fn emu_backup_restore(app: AppHandle, id: String) -> Result<(), String> {
    blocking(app, move |env, log| backup::restore(env, &id, true, log)).await
}

#[tauri::command]
pub async fn emu_backup_delete(app: AppHandle, id: String) -> Result<(), String> {
    blocking(app, move |env, log| backup::delete(env, &id, true, log)).await
}

#[tauri::command]
pub async fn emu_available_images(app: AppHandle) -> Result<Vec<SystemImage>, String> {
    blocking(app, |env, _| images::available(env)).await
}

#[tauri::command]
pub async fn emu_image_install(app: AppHandle, package: String) -> Result<(), String> {
    blocking(app, move |env, log| images::install(env, &package, true, log)).await
}

#[tauri::command]
pub async fn emu_image_uninstall(app: AppHandle, package: String) -> Result<(), String> {
    blocking(app, move |env, log| images::uninstall(env, &package, true, log)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_confirmations_carry_the_mark() {
        let ask = emulator::Error::new(ErrorKind::NeedsConfirmation, "data is lost");
        assert_eq!(error_text(ask), "needs_confirmation: data is lost");
        assert_eq!(error_text(emulator::Error::failed("boom")), "boom");
    }
}
