//! Configuration GUI and entry point: edits the settings, keeps the operator name table, and
//! starts or stops the overlay, which runs the collector.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod error;
mod launcher;
mod operators;
mod settings;

use error::Error;
use launcher::Overlay;
use serde::Serialize;
use settings::{Language, Settings};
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

fn settings_path(app: &AppHandle) -> Result<PathBuf, Error> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join(settings::FILE_NAME))
        .map_err(|error| Error::ConfigDir {
            detail: error.to_string(),
        })
}

/// The downloaded operator name table, in the app data directory.
fn operators_path(app: &AppHandle) -> Result<PathBuf, Error> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(operators::FILE_NAME))
        .map_err(|error| Error::DataDir {
            detail: error.to_string(),
        })
}

#[tauri::command]
fn load_settings(app: AppHandle) -> Result<Settings, Error> {
    let path = settings_path(&app)?;
    settings::load(&path).map_err(|error| Error::read_settings(&path, error))
}

#[tauri::command]
fn save_settings(app: AppHandle, settings: Settings) -> Result<(), Error> {
    settings.validate()?;
    let path = settings_path(&app)?;
    settings::save(&path, &settings).map_err(|error| Error::write_settings(&path, error))
}

/// Starts the overlay with the saved settings, in `language`: the one the GUI shows, so that the
/// overlay never detects a different system language (under Proton it sees the game's locale).
#[tauri::command]
async fn start_overlay(
    app: AppHandle,
    session: State<'_, Session>,
    language: Language,
) -> Result<(), Error> {
    let mut current = session.lock();
    if let Some(overlay) = current.as_mut()
        && overlay.exit_status().map_err(Error::start)?.is_none()
    {
        return Err(Error::AlreadyRunning);
    }
    // It has exited; end anything it left, such as a collector still holding its lock.
    if let Some(previous) = current.take() {
        previous.stop()?;
    }
    // The downloaded name table; without one the overlay reads the bundled table next to it.
    let names = operators_path(&app)?;
    let names = names.is_file().then_some(names);
    let settings = Settings {
        language,
        ..load_settings(app)?
    };
    settings.validate()?;
    let overlay = Overlay::start(&launcher::overlay_path()?, &settings, names.as_deref())?;
    *current = Some(overlay);
    Ok(())
}

#[tauri::command]
async fn stop_overlay(session: State<'_, Session>) -> Result<(), Error> {
    let overlay = session.lock().take();
    match overlay {
        Some(overlay) => overlay.stop(),
        None => Ok(()),
    }
}

#[tauri::command]
fn overlay_status(session: State<'_, Session>) -> Result<OverlayStatus, Error> {
    let mut current = session.lock();
    let Some(overlay) = current.as_mut() else {
        return Ok(OverlayStatus::Stopped);
    };
    let status = overlay
        .exit_status()
        .map_err(|error| Error::OverlayStatus {
            detail: error.to_string(),
        })?;
    Ok(match status {
        None => OverlayStatus::Running,
        Some(status) => OverlayStatus::Exited {
            code: status.code(),
            message: overlay.last_message(),
        },
    })
}

#[tauri::command]
fn operator_table(app: AppHandle) -> Result<Option<operators::Table>, Error> {
    operators::current(&operators_path(&app)?, operators::bundled().as_deref())
}

/// Saves a downloaded operator name table; a running overlay keeps its names until it restarts.
#[tauri::command]
fn save_operators(app: AppHandle, data: String) -> Result<operators::Saved, Error> {
    operators::save(&operators_path(&app)?, data.as_bytes())
}

fn main() {
    let app = tauri::Builder::default()
        .manage(Session::default())
        .invoke_handler(tauri::generate_handler![
            load_settings,
            save_settings,
            start_overlay,
            stop_overlay,
            overlay_status,
            operator_table,
            save_operators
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
            eprintln!("Cannot stop the overlay: {error:?}");
        }
    });
}
