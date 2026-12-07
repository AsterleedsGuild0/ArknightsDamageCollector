//! Configuration GUI and entry point: edits the settings and starts or stops the overlay, which
//! runs the collector.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod launcher;
mod settings;

use launcher::Overlay;
use serde::Serialize;
use settings::Settings;
use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
};
use tauri::{AppHandle, Manager, RunEvent, State};

#[derive(Default)]
struct Session(Mutex<Option<Overlay>>);

impl Session {
    fn lock(&self) -> MutexGuard<'_, Option<Overlay>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum OverlayStatus {
    Stopped,
    Running,
    Exited {
        code: Option<i32>,
        message: Option<String>,
    },
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join(settings::FILE_NAME))
        .map_err(|error| format!("Cannot locate the config directory: {error}"))
}

#[tauri::command]
fn load_settings(app: AppHandle) -> Result<Settings, String> {
    let path = settings_path(&app)?;
    settings::load(&path).map_err(|error| format!("Cannot read {}: {error}", path.display()))
}

#[tauri::command]
fn save_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    settings.validate()?;
    let path = settings_path(&app)?;
    settings::save(&path, &settings)
        .map_err(|error| format!("Cannot write {}: {error}", path.display()))
}

/// Starts the overlay with the saved settings.
#[tauri::command]
async fn start_overlay(app: AppHandle, session: State<'_, Session>) -> Result<(), String> {
    let mut current = session.lock();
    if let Some(overlay) = current.as_mut()
        && overlay
            .exit_status()
            .map_err(|error| error.to_string())?
            .is_none()
    {
        return Err("The overlay is already running.".into());
    }
    // It has exited; end anything it left, such as a collector still holding its lock.
    if let Some(previous) = current.take() {
        previous
            .stop()
            .map_err(|error| format!("Cannot stop the previous overlay: {error}"))?;
    }
    let settings = load_settings(app)?;
    settings.validate()?;
    let path = launcher::overlay_path().map_err(|error| error.to_string())?;
    let overlay = Overlay::start(&path, &settings)
        .map_err(|error| format!("Cannot start the overlay: {error}"))?;
    *current = Some(overlay);
    Ok(())
}

#[tauri::command]
async fn stop_overlay(session: State<'_, Session>) -> Result<(), String> {
    let overlay = session.lock().take();
    match overlay {
        Some(overlay) => overlay
            .stop()
            .map_err(|error| format!("Cannot stop the overlay: {error}")),
        None => Ok(()),
    }
}

#[tauri::command]
fn overlay_status(session: State<'_, Session>) -> Result<OverlayStatus, String> {
    let mut current = session.lock();
    let Some(overlay) = current.as_mut() else {
        return Ok(OverlayStatus::Stopped);
    };
    Ok(
        match overlay.exit_status().map_err(|error| error.to_string())? {
            None => OverlayStatus::Running,
            Some(status) => OverlayStatus::Exited {
                code: status.code(),
                message: overlay.last_message(),
            },
        },
    )
}

fn main() {
    let app = tauri::Builder::default()
        .manage(Session::default())
        .invoke_handler(tauri::generate_handler![
            load_settings,
            save_settings,
            start_overlay,
            stop_overlay,
            overlay_status
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|error| {
            eprintln!("Cannot start the application: {error}");
            std::process::exit(1);
        });
    app.run(|app, event| {
        // The overlay belongs to this window; closing the app ends it and the collector.
        if let RunEvent::Exit = event
            && let Some(overlay) = app.state::<Session>().lock().take()
            && let Err(error) = overlay.stop()
        {
            eprintln!("Cannot stop the overlay: {error}");
        }
    });
}
