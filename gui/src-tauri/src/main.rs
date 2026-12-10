//! Configuration GUI and entry point: edits the settings, keeps the operator name table, and
//! starts or stops the overlay, which runs the collector. Only one GUI runs at a time.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod error;
mod launcher;
mod locale;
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

/// The overlay this GUI started. Start, stop and language switches hold `lifecycle` throughout, so
/// they run one at a time: a start never overlaps the end of the previous stop, which on Linux
/// ends every process this GUI started. `overlay` is locked only briefly, so `overlay_status` on
/// the main thread never waits for a slow start or stop.
#[derive(Default)]
struct Session {
    lifecycle: Mutex<()>,
    overlay: Mutex<Option<Overlay>>,
    /// The language the GUI shows, updated at once on every switch. Whoever holds `lifecycle`
    /// applies this latest value, not the one it was called with, so the last switch wins even
    /// when switches wait behind a slow start in any order.
    language: Mutex<Language>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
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

/// What the Overlay page copies to troubleshoot an overlay that exited: where the collector is,
/// how the overlay was started, and why it exited.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    version: &'static str,
    os: &'static str,
    collector: String,
    command_line: Vec<String>,
    code: Option<i32>,
    message: Option<String>,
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

/// Starts the overlay with the saved settings, in the language the GUI shows, so that the overlay
/// never detects a different system language (under Proton it sees the game's locale). A switch
/// made while this start waits for or holds `lifecycle` takes effect instead of `language`.
#[tauri::command]
async fn start_overlay(
    app: AppHandle,
    session: State<'_, Session>,
    language: Language,
) -> Result<(), Error> {
    *lock(&session.language) = language;
    let _lifecycle = lock(&session.lifecycle);
    let previous = {
        let mut current = lock(&session.overlay);
        if let Some(overlay) = current.as_mut()
            && overlay.exit_status().map_err(Error::start)?.is_none()
        {
            return Err(Error::AlreadyRunning);
        }
        current.take()
    };
    // It has exited; end anything it left, such as a collector still holding its lock.
    if let Some(previous) = previous {
        previous.stop()?;
    }
    // The first usable name table; the GUI shows the damaged ones it passed over.
    let names = operators::current(&operators_path(&app)?, operators::bundled().as_deref())
        .table
        .map(|table| table.path);
    let settings = Settings {
        language: *lock(&session.language),
        ..load_settings(app)?
    };
    settings.validate()?;
    let overlay = Overlay::start(&launcher::overlay_path()?, &settings, names.as_deref())?;
    *lock(&session.overlay) = Some(overlay);
    Ok(())
}

/// Returns once the overlay and the collector are gone; a start waits for that.
#[tauri::command]
async fn stop_overlay(session: State<'_, Session>) -> Result<(), Error> {
    let _lifecycle = lock(&session.lifecycle);
    let overlay = lock(&session.overlay).take();
    match overlay {
        Some(overlay) => overlay.stop(),
        None => Ok(()),
    }
}

#[tauri::command]
fn overlay_status(session: State<'_, Session>) -> Result<OverlayStatus, Error> {
    let mut current = lock(&session.overlay);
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

/// The troubleshooting report for the overlay this GUI started, once it has exited.
#[tauri::command]
fn overlay_report(session: State<'_, Session>) -> Result<Option<Report>, Error> {
    let mut current = lock(&session.overlay);
    let Some(overlay) = current.as_mut() else {
        return Ok(None);
    };
    let status = overlay
        .exit_status()
        .map_err(|error| Error::OverlayStatus {
            detail: error.to_string(),
        })?;
    Ok(status.map(|status| Report {
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        collector: overlay.collector().display().to_string(),
        command_line: overlay.command_line().to_vec(),
        code: status.code(),
        message: overlay.last_message(),
    }))
}

/// Puts `text` on the system clipboard. In a live test under niri, the WebView's
/// `navigator.clipboard.writeText` resolved on WebKitGTK, but the text never reached the clipboard.
#[tauri::command]
fn copy_text(app: AppHandle, text: String) -> Result<(), Error> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard()
        .write_text(text)
        .map_err(|error| Error::Clipboard {
            detail: error.to_string(),
        })
}

#[tauri::command]
fn operator_table(app: AppHandle) -> Result<operators::Current, Error> {
    Ok(operators::current(
        &operators_path(&app)?,
        operators::bundled().as_deref(),
    ))
}

/// Saves a downloaded operator name table; a running overlay keeps its names until it restarts.
#[tauri::command]
fn save_operators(app: AppHandle, data: String) -> Result<operators::Saved, Error> {
    operators::save(&operators_path(&app)?, data.as_bytes())
}

/// Switches the overlay to `language`, the one the GUI now shows. A switch during a start waits
/// for it and then reaches the new overlay; without a running overlay it only records the
/// language, which the next start takes.
#[tauri::command]
async fn set_overlay_language(
    session: State<'_, Session>,
    language: Language,
) -> Result<(), Error> {
    *lock(&session.language) = language;
    let _lifecycle = lock(&session.lifecycle);
    let Some(code) = lock(&session.language).code() else {
        return Ok(());
    };
    let mut current = lock(&session.overlay);
    let Some(overlay) = current.as_mut() else {
        return Ok(());
    };
    let failed = |error: std::io::Error| Error::OverlayLanguage {
        detail: error.to_string(),
    };
    // One that has exited reads nothing; the next start passes the language again.
    if overlay.exit_status().map_err(failed)?.is_some() {
        return Ok(());
    }
    overlay.set_language(code).map_err(failed)
}

/// The system's preferred UI languages, most preferred first, for "Follow system".
#[tauri::command]
fn system_languages() -> Vec<String> {
    locale::preferred()
}

/// Brings the open window forward when the GUI is started again; the new start then exits.
/// Wayland compositors may refuse it the focus, because the new start's activation token does
/// not reach this process, so there the window also asks for attention.
fn show_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    #[cfg(target_os = "linux")]
    let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
}

fn main() {
    let app = tauri::Builder::default()
        // Registered first, so a second start hands over and exits before anything else runs.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_window(app)
        }))
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(Session::default())
        .invoke_handler(tauri::generate_handler![
            load_settings,
            save_settings,
            start_overlay,
            stop_overlay,
            overlay_status,
            overlay_report,
            copy_text,
            set_overlay_language,
            system_languages,
            operator_table,
            save_operators
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|error| {
            eprintln!("Cannot start the application: {error}");
            std::process::exit(1);
        });
    app.run(|app, event| {
        // The overlay belongs to this window; closing the app ends it and the collector, once a
        // start or stop in progress has finished.
        if let RunEvent::Exit = event {
            let session = app.state::<Session>();
            let _lifecycle = lock(&session.lifecycle);
            let overlay = lock(&session.overlay).take();
            if let Some(overlay) = overlay
                && let Err(error) = overlay.stop()
            {
                eprintln!("Cannot stop the overlay: {error:?}");
            }
        }
    });
}
