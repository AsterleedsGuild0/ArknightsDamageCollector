//! Configuration GUI and entry point: edits the settings, keeps the operator name table, and
//! starts or stops the overlay, which runs the collector. Only one GUI runs at a time.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod error;
#[cfg(not(target_os = "macos"))]
mod launcher;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod launcher;
mod live;
mod locale;
mod operators;
mod settings;

use error::Error;
use launcher::Overlay;
use live::Input;
use serde::{Deserialize, Serialize};
use settings::{Language, LayoutOrder, LayoutReport, OverlayConfig, Settings};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

/// Start, stop and stdin commands hold `lifecycle` throughout. Polling `overlay` on the main
/// thread never waits for a stop, a settings write, or a full stdin pipe.
#[derive(Default)]
struct Session {
    lifecycle: Mutex<Option<Input>>,
    overlay: Mutex<Option<Overlay>>,
    /// The language the GUI shows, updated at once on every switch. Whoever holds `lifecycle`
    /// applies this latest value, not the one it was called with, so the last switch wins even
    /// when switches wait behind a slow start in any order.
    language: Mutex<Language>,
    /// Serializes settings writes, layout revisions and GUI notifications. The layout reader
    /// never takes `lifecycle`, so Stop can drain it.
    settings: Mutex<LayoutOrder>,
    live: live::Feed,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    // Called with lifecycle held after releasing the status mutex. Keeps `input` alive until
    // `finish` stops any Linux native collector bridge and flushes its final exit status.
    fn finish_with(
        &self,
        mut overlay: Overlay,
        input: Option<Input>,
        finish: fn(&mut Overlay, Option<Input>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let result = finish(&mut overlay, input);
        // Keep ownership only if cleanup itself failed. A failed archive after the child
        // exited must not leave the GUI running or make the user retry Stop before Start.
        if matches!(result, Err(Error::StopOverlay { .. } | Error::StopTimedOut)) {
            *lock(&self.overlay) = Some(overlay);
        }
        result
    }

    fn finish(&self, overlay: Overlay, input: Option<Input>) -> Result<(), Error> {
        #[cfg(target_os = "macos")]
        let stop = Overlay::stop_with_input;
        #[cfg(not(target_os = "macos"))]
        let stop = Overlay::stop;
        self.finish_with(overlay, input, stop)
    }

    fn cleanup(&self, overlay: Overlay, input: Option<Input>) -> Result<(), Error> {
        #[cfg(target_os = "macos")]
        let cleanup = Overlay::stop_with_input;
        #[cfg(not(target_os = "macos"))]
        let cleanup = Overlay::cleanup;
        self.finish_with(overlay, input, cleanup)
    }

    fn initial_write_failed(&self, overlay: Overlay, error: io::Error) -> Result<(), Error> {
        #[cfg(target_os = "macos")]
        {
            // The bridge may have exited before reading even one byte. Keep
            // its exit report available to the same status poll as a later exit.
            let mut overlay = overlay;
            let result = overlay.finish_failed_start();
            *lock(&self.overlay) = Some(overlay);
            result?;
        }
        #[cfg(not(target_os = "macos"))]
        self.cleanup(overlay, None)?;
        Err(Error::start(error))
    }

    fn send(
        &self,
        lifecycle: &mut Option<Input>,
        send: impl FnOnce(&mut Input) -> io::Result<()>,
    ) -> io::Result<bool> {
        let Some(input) = lifecycle else {
            return Ok(false);
        };
        let running = lock(&self.overlay)
            .as_mut()
            .expect("a command pipe belongs to an overlay")
            .is_running()?;
        if running {
            send(input)?;
        }
        Ok(running)
    }
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum OverlayStatus {
    Stopped,
    Running {
        editing: bool,
        #[serde(rename = "collectorKind")]
        collector_kind: &'static str,
    },
    Exited(Exit),
}

/// Everything the Overlay page shows and copies about one exit, read at once, so its warning, the
/// troubleshooting report and the note on copying it always describe the same exit.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Exit {
    /// Which of this GUI's overlays exited.
    id: u64,
    code: Option<i32>,
    message: Option<String>,
    version: &'static str,
    os: &'static str,
    collector: String,
    program: String,
    args: Vec<String>,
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

fn read_settings(path: &Path) -> Result<Settings, Error> {
    settings::load(path).map_err(|error| Error::read_settings(path, error))
}

#[tauri::command]
fn load_settings(app: AppHandle) -> Result<Settings, Error> {
    read_settings(&settings_path(&app)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedForm {
    sequence: u64,
    settings: Settings,
    delivery_error: Option<Error>,
    layout: OverlayConfig,
}

/// Saves the form. Only placed coordinates changed from `base` reach the running overlay.
#[tauri::command]
fn enhanced_collector_available(collector_path: String) -> bool {
    let Ok(overlay) = launcher::overlay_path() else {
        return false;
    };
    let trimmed = collector_path.trim();
    let custom = (!trimmed.is_empty()).then(|| Path::new(trimmed));
    launcher::has_enhanced_collector(&overlay, custom)
}

#[tauri::command]
async fn save_settings(
    app: AppHandle,
    session: State<'_, Session>,
    mut settings: Settings,
    base: OverlayConfig,
    restore: Option<settings::RestoreScope>,
    undo: Option<u64>,
) -> Result<SavedForm, Error> {
    settings.validate()?;
    if settings.collector_mode == settings::CollectorMode::Enhanced
        || (settings.collector_mode == settings::CollectorMode::Auto
            && settings.collector_path().is_some())
    {
        launcher::validate_collector(&launcher::overlay_path()?, &settings)?;
    }
    let path = settings_path(&app)?;
    let mut lifecycle = lock(&session.lifecycle);
    let (update, revision, sequence, layout) =
        lock(&session.settings).save_form(&path, &mut settings, &base, restore, undo)?;
    // The form owner gets the committed snapshot directly. A failed live
    // delivery does not undo a successful write or discard its Undo action.
    let delivery_error = session
        .send(&mut lifecycle, |input| input.update(revision, &update))
        .err()
        .map(|error| Error::OverlayConfig {
            detail: error.to_string(),
        });
    Ok(SavedForm {
        sequence,
        settings,
        delivery_error,
        layout,
    })
}

fn record_layout(app: &AppHandle, path: &Path, report: LayoutReport) {
    let session = app.state::<Session>();
    let mut order = lock(&session.settings);
    if let Some(result) = order.save_layout(path, report) {
        let event = if result.error.is_some() {
            "overlay-layout-error"
        } else {
            "overlay-layout"
        };
        if let Err(error) = app.emit(event, &result) {
            eprintln!("Cannot notify the GUI of {event}: {error}");
        }
    }
}

fn start_overlay_locked(
    app: &AppHandle,
    session: &Session,
    lifecycle: &mut Option<Input>,
    language: Language,
) -> Result<(), Error> {
    *lock(&session.language) = language;
    let previous = {
        let mut current = lock(&session.overlay);
        if let Some(overlay) = current.as_mut()
            && overlay.is_running().map_err(Error::start)?
        {
            return Err(Error::AlreadyRunning);
        }
        current.take()
    };
    let previous_input = lifecycle.take();
    // It has exited; end anything it left, such as a collector still holding its lock.
    if let Some(previous) = previous {
        session.cleanup(previous, previous_input)?;
    }
    // The first usable name table; the GUI shows the damaged ones it passed over.
    let names = operators::current(&operators_path(app)?, operators::bundled().as_deref())
        .table
        .map(|table| table.path);
    let path = settings_path(app)?;
    let (settings, revision, started) = {
        let mut order = lock(&session.settings);
        let settings = Settings {
            language: *lock(&session.language),
            ..read_settings(&path)?
        };
        (settings, order.start(), order.next_sequence())
    };
    settings.validate()?;
    let handle = app.clone();
    let on_layout = move |layout| record_layout(&handle, &path, layout);
    let (overlay, mut input) = Overlay::start(
        // The initial layout revision uniquely identifies this overlay for exit reports.
        revision,
        &launcher::overlay_path()?,
        &settings,
        names.as_deref(),
        &session.live,
        on_layout,
    )?;
    if let Err(error) = input.update(revision, &settings.overlay) {
        drop(input);
        return session.initial_write_failed(overlay, error);
    }
    *lock(&session.overlay) = Some(overlay);
    *lifecycle = Some(input);
    if let Err(error) = app.emit("overlay-layout-started", started) {
        eprintln!("Cannot notify the GUI of the initial layout: {error}");
    }
    Ok(())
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
    let mut lifecycle = lock(&session.lifecycle);
    start_overlay_locked(&app, &session, &mut lifecycle, language)
}


/// Returns once the overlay and the collector are gone; a start waits for that.
#[tauri::command]
async fn stop_overlay(session: State<'_, Session>) -> Result<(), Error> {
    let mut lifecycle = lock(&session.lifecycle);
    // Retire it from status polling before EOF: a fast final flush belongs to this Stop,
    // not to the spontaneous-exit report.
    let overlay = lock(&session.overlay).take();
    let input = lifecycle.take();
    match overlay {
        Some(overlay) => session.finish(overlay, input),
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
        None => OverlayStatus::Running {
            editing: overlay.editing,
            collector_kind: overlay.collector_kind(),
        },
        Some(status) => OverlayStatus::Exited(Exit {
            id: overlay.id(),
            code: status.code(),
            message: overlay.last_message(),
            version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
            collector: overlay.collector().display().to_string(),
            program: overlay.program().to_owned(),
            args: overlay.args().to_vec(),
        }),
    })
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
    let mut lifecycle = lock(&session.lifecycle);
    let Some(code) = lock(&session.language).code() else {
        return Ok(());
    };
    session
        .send(&mut lifecycle, |input| input.language(code))
        .map(drop)
        .map_err(|error| Error::OverlayLanguage {
            detail: error.to_string(),
        })
}

/// Edit mode belongs only to the running process, including across WebView reloads.
#[tauri::command]
async fn set_overlay_edit(session: State<'_, Session>, on: bool) -> Result<(), Error> {
    let mut lifecycle = lock(&session.lifecycle);
    if session
        .send(&mut lifecycle, |input| input.edit(on))
        .map_err(|error| Error::OverlayEdit {
            detail: error.to_string(),
        })?
    {
        lock(&session.overlay)
            .as_mut()
            .expect("running overlay")
            .editing = on;
    }
    Ok(())
}

/// The system's preferred UI languages, most preferred first, for "Follow system".
#[tauri::command]
fn system_languages() -> Vec<String> {
    locale::preferred()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeCapabilities {
    native_stats: bool,
    auto_start: bool,
    platform: &'static str,
}

#[tauri::command]
fn runtime_capabilities() -> RuntimeCapabilities {
    RuntimeCapabilities {
        native_stats: true,
        auto_start: cfg!(target_os = "macos"),
        platform: std::env::consts::OS,
    }
}

#[tauri::command]
fn subscribe_live(session: State<'_, Session>, on_event: tauri::ipc::Channel<live::Snapshot>) {
    session.live.subscribe(on_event);
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum LiveAction {
    Pause,
    Resume,
    ShowGame,
}

#[tauri::command]
async fn live_action(session: State<'_, Session>, action: LiveAction) -> Result<(), Error> {
    let mut lifecycle = lock(&session.lifecycle);
    let sent = session
        .send(&mut lifecycle, |input| {
            input.send(match action {
                LiveAction::Pause => "pause",
                LiveAction::Resume => "resume",
                LiveAction::ShowGame => "show-game",
            })
        })
        .map_err(|error| Error::LiveAction {
            detail: error.to_string(),
        })?;
    if !sent {
        return Err(Error::LiveStopped);
    }
    Ok(())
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
            enhanced_collector_available,
            start_overlay,
            stop_overlay,
            overlay_status,
            copy_text,
            set_overlay_language,
            set_overlay_edit,
            system_languages,
            runtime_capabilities,
            subscribe_live,
            live_action,
            operator_table,
            save_operators
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|error| {
            eprintln!("Cannot start the application: {error}");
            std::process::exit(1);
        });
    app.run(|app, event| {
        #[cfg(target_os = "macos")]
        if matches!(&event, RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { .. }, .. } if label == "main") {
            app.exit(0);
        }
        // The overlay belongs to this window; closing the app ends it and the collector, once a
        // start or stop in progress has finished.
        if let RunEvent::Exit = event {
            let session = app.state::<Session>();
            let mut lifecycle = lock(&session.lifecycle);
            let overlay = lock(&session.overlay).take();
            let input = lifecycle.take();
            if let Some(overlay) = overlay
                && let Err(error) = session.finish(overlay, input)
            {
                eprintln!("Cannot stop the overlay: {error:?}");
            }
        }
    });
}
