//! The UI thread wakes on input, collector snapshots and the next scheduled deadline. Live GUI
//! observations follow the collector; widget painting and game-window placement have their own clock.
use crate::{
    camera::Camera,
    camera_file::FileCameraHost,
    camera_link::Link,
    capture::{self, Board, UnitTile},
    collector::Collector,
    config::{self, Config, WidgetId},
    game::{self, Lookup},
    names,
    options::{self, Command},
    paint::Painter,
    placement::{self, Drag},
    protocol::{STOP, frame_timer, interval, next_tick},
    text,
    view::{self, Picture, Rect},
    wide,
    widget::{self, Input, Window},
};
use std::{
    cell::Cell,
    env, fs,
    io::{self, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, SetLastError, WPARAM,
    },
    Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType},
    System::{
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateMutexW, GetCurrentThreadId, INFINITE, SetWaitableTimer},
    },
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DispatchMessageW, GetCursorPos, HMENU, IDI_APPLICATION, LoadIconW, MB_ICONERROR, MB_OK,
            MENUINFO, MESSAGEBOX_STYLE, MF_STRING, MIM_STYLE, MNS_MODELESS, MSG, MessageBoxW,
            MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostMessageW,
            PostThreadMessageW, QS_ALLINPUT, RegisterClassExW, SetForegroundWindow, SetMenuInfo,
            TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_COMMAND, WM_CONTEXTMENU,
            WM_LBUTTONUP, WM_NULL, WM_QUIT, WM_RBUTTONUP, WM_UNINITMENUPOPUP, WNDCLASSEXW,
            WS_OVERLAPPED,
        },
    },
};

const CAPTION: &str = "Arknights Damage Overlay";
const TRAY_MESSAGE: u32 = WM_APP + 1;
const STOP_GRACE: Duration = Duration::from_millis(1500);
const STOP_POLL: Duration = Duration::from_millis(20);
/// Yield to window messages and painting between bursts; remaining entries stay queued in order.
const LIVE_BATCH: usize = 32;
const LIVE_BUDGET: Duration = Duration::from_millis(5);
const LOOKUP: Duration = Duration::from_millis(500);
const GAME_GONE: Duration = Duration::from_secs(5);
/// Without a tray under Wine, an overlay that never finds the game would linger; it exits instead.
const GAME_WAIT: Duration = Duration::from_secs(60);
const MENU_TOGGLE: i32 = 1;
const MENU_EXIT: i32 = 2;
/// How far above its health bar a label goes, in tile widths there: about an operator's height.
const HEAD_HEIGHT: f64 = 1.3;

thread_local! {
    static TRAY_CLICKED: Cell<bool> = const { Cell::new(false) };
    static TRAY_COMMAND: Cell<i32> = const { Cell::new(0) };
    static MENU_CLOSED: Cell<bool> = const { Cell::new(false) };
}

pub fn main() {
    let options = match options::parse(env::args_os().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => return message(options::USAGE, MB_OK),
        Err(error) => fail(&format!("{error}\n\n{}", options::USAGE)),
    };
    text::set_lang(options.lang.unwrap_or_else(text::system));
    let config = match &options.config {
        Some(path) => fs::read_to_string(path)
            .map_err(|error| text::cannot_read(path, error))
            .and_then(|text| Config::parse(&text).map_err(text::invalid_config))
            .unwrap_or_else(|error| fail(&error)),
        None => Config::default(),
    };
    let (config, layout_revision) = if options.initial_update {
        options::initial_update(io::stdin().lock(), &config)
            .unwrap_or_else(|error| fail(&text::invalid_config(error)))
    } else {
        (config, 0)
    };
    // Unusable tables are reported on stderr and passed over: the names are optional, capturing
    // is not.
    let bundled = env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(names::FILE_NAME));
    text::init_names(names::load(
        options.operators.as_deref(),
        bundled.as_deref(),
        |line| eprintln!("{line}"),
    ));
    // SAFETY: Called before any window exists; failure leaves the default awareness.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let _instance = single_instance();
    let self_exe = env::current_exe().unwrap_or_else(|error| fail(&text::cannot_locate_program(error)));
    let plan = options::resolve_collector_plan(
        &self_exe,
        options.collector.as_deref(),
        options.collector_mode,
    );
    let collector_exe = plan.primary;
    let output = options
        .output
        .clone()
        .or_else(|| {
            env::var_os("LOCALAPPDATA").map(|dir| {
                PathBuf::from(dir)
                    .join("ArknightsDamageCollector")
                    .join("captures")
            })
        })
        .unwrap_or_else(|| fail(text::no_local_app_data()));
    widget::register().unwrap_or_else(|error| fail(&text::cannot_register_widgets(error)));
    let painter = Painter::new().unwrap_or_else(|error| fail(&text::cannot_draw_widget(error)));
    // No tray under Wine: on niri it is a separate X11 window, and the overlay exits with the
    // game there anyway.
    let wine = game::under_wine();
    let controller = (!wine).then(|| {
        controller_window().unwrap_or_else(|error| fail(&text::cannot_create_tray(error)))
    });
    let _tray = controller.and_then(Tray::add);

    let thread_id = message_thread();
    let (camera_token, camera_link) = Link::create(config.camera_hz)
        .unwrap_or_else(|error| fail(&text::cannot_create_camera_link(error)));
    camera_link.set_enabled(config.widgets.heads.enabled);
    let builtin = self_exe.with_file_name(crate::protocol::COLLECTOR_EXE);
    let (collector, camera_file, wine_enhanced_fallback, fallback_collector, initial_kind) =
        if options.external_feed {
            let cam_file = options.camera_file.as_deref().map(|path| {
                let host = FileCameraHost::open(path, config.camera_hz)
                    .unwrap_or_else(|error| fail(&text::cannot_create_camera_link(error)));
                host.set_enabled(config.widgets.heads.enabled);
                host
            });
            let (tier2, tier3) = match options.collector_mode {
                options::CollectorMode::Auto => {
                    if collector_exe != builtin && collector_exe.is_file() {
                        (Some(collector_exe), plan.fallback)
                    } else {
                        (None, builtin.is_file().then_some(builtin))
                    }
                }
                options::CollectorMode::Enhanced => {
                    let tier2 = options
                        .collector
                        .is_some()
                        .then_some(collector_exe)
                        .filter(|p| p.is_file());
                    (tier2, None)
                }
                options::CollectorMode::Readonly => (None, builtin.is_file().then_some(builtin)),
            };
            (Collector::external(), cam_file, tier2, tier3, "nativeHook")
        } else {
            let kind = collector_kind_for_exe(&collector_exe, wine);
            let child = Collector::spawn(
                &collector_exe,
                &output,
                &config,
                camera_token,
                options.allow_uac,
                move || {
                    wake(thread_id);
                },
            )
            .unwrap_or_else(|error| fail(&text::cannot_start(&collector_exe, error)));
            (child, None, None, plan.fallback, kind)
        };
    let mut live_output = capture::LiveOutput::default();
    live_output.set_collector_kind(Some(initial_kind));
    let now = Instant::now();
    let mut app = App {
        commands: commands(thread_id, options.live),
        wine,
        live: options.live,
        paused: None,
        live_output,
        collector,
        wine_enhanced_fallback,
        fallback_collector,
        fallback_code: None,
        output,
        camera_token,
        allow_uac: options.allow_uac,
        thread_id,
        camera_link,
        camera_file,
        problem: None,
        board: Board::new(keep(&config)),
        sample: Board::sample(),
        config,
        layout_revision,
        edit: false,
        drag: None,
        painter,
        game: None,
        base: 0.0,
        client_width: 0,
        rebuild: true,
        hidden: false,
        seen_game: false,
        missing_since: None,
        next_status: now,
        next_frame: now,
        next_lookup: now,
        stop_by: None,
    };
    app.emit_live();
    app.run(controller);
}

/// How long a battle's damage stays after it ends; `None` until the next battle starts.
fn keep(config: &Config) -> Option<Duration> {
    (config.keep_seconds > 0).then(|| Duration::from_secs(config.keep_seconds.into()))
}

/// PostThreadMessage requires the destination to have a message queue, even under Wine when
/// there is no tray window and the game hasn't been found yet.
fn message_thread() -> u32 {
    let mut message = MSG::default();
    // SAFETY: A non-removing peek creates this thread's queue; the out pointer is valid.
    unsafe {
        PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
        GetCurrentThreadId()
    }
}

fn wake(thread_id: u32) {
    // SAFETY: A payload-free message to the UI queue created before either reader starts.
    unsafe { PostThreadMessageW(thread_id, WM_NULL, 0, 0) };
}

/// Read commands off the UI thread and wake it immediately even at a 1 Hz widget refresh rate.
fn commands(thread_id: u32, live: bool) -> Receiver<Command> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            match options::command(&line) {
                Some(Ok(command)) => {
                    if sender.send(command).is_err() {
                        return;
                    }
                    wake(thread_id);
                }
                Some(Err(error)) => eprintln!("{}", text::invalid_config(error)),
                None => {}
            }
        }
        if live && sender.send(Command::Quit).is_ok() {
            wake(thread_id);
        }
    });
    receiver
}

/// The game window, one window per placed widget in `WidgetId::PLACED` order, the copy of a
/// held widget that follows the pointer under Wine, and the label windows with the tiles they
/// label.
struct Game {
    hwnd: HWND,
    widgets: Vec<(WidgetId, Window)>,
    ghost: Window,
    heads: Vec<(Option<UnitTile>, Window)>,
    covered: Vec<Rect>,
}

struct App {
    commands: Receiver<Command>,
    wine: bool,
    live: bool,
    /// The frozen display. The live board still consumes transitions and capture lines.
    paused: Option<Board>,
    live_output: capture::LiveOutput,
    collector: Collector,
    /// Optional Tier-2 Wine/Proton enhanced `.exe` tried when Tier-1 native Linux ELF is denied.
    wine_enhanced_fallback: Option<PathBuf>,
    fallback_collector: Option<PathBuf>,
    /// Exit code of the enhanced collector that triggered automatic read-only fallback;
    /// translated on demand (follows live `Command::Lang` changes) and cleared as soon as the
    /// read-only fallback emits its first `adc-state` event or snapshot.
    fallback_code: Option<Option<i32>>,
    output: PathBuf,
    camera_token: [u8; 16],
    allow_uac: bool,
    thread_id: u32,
    camera_link: Link,
    /// Optional `ADC3` file-backed 60 Hz camera host active while `--external-feed` runs.
    camera_file: Option<FileCameraHost>,
    /// A pipe failure. Drain the child so a more specific final diagnostic can take precedence.
    problem: Option<String>,
    board: Board,
    /// Shown in edit mode while there is no battle to show.
    sample: Board,
    config: Config,
    layout_revision: u64,
    edit: bool,
    drag: Option<Drag>,
    painter: Painter,
    game: Option<Game>,
    /// The scale from the game's height, which widget scales multiply.
    base: f32,
    client_width: i32,
    rebuild: bool,
    hidden: bool,
    seen_game: bool,
    missing_since: Option<Instant>,
    next_status: Instant,
    next_frame: Instant,
    next_lookup: Instant,
    stop_by: Option<Instant>,
}

impl App {
    fn run(&mut self, controller: Option<HWND>) {
        let mut message = MSG::default();
        let timer = frame_timer();
        let mut popup = None;
        loop {
            // SAFETY: `message` is a valid out pointer for the whole loop.
            while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                if message.message == WM_QUIT {
                    self.stop(None);
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if MENU_CLOSED.replace(false) {
                popup = None;
            }
            if TRAY_CLICKED.replace(false)
                && self.stop_by.is_none()
                && popup.is_none()
                && let Some(controller) = controller
            {
                popup = self.menu(controller);
            }
            let choice = TRAY_COMMAND.replace(0);
            match choice {
                MENU_TOGGLE => self.hidden = !self.hidden,
                MENU_EXIT => self.stop(Some(text::closed_from_tray())),
                _ => {}
            }
            let backlog = self.tick(choice == MENU_TOGGLE);
            if let Some(exit) = self.collector.finished() {
                if self.stop_by.is_none()
                    && crate::protocol::is_fallback_exit_code(exit.code())
                    && self.fallback_collector.is_some()
                {
                    let now = Instant::now();
                    if self.drain_collector_for_switch(now)
                        && let Some(fallback_exe) = self.fallback_collector.take()
                    {
                        let code = exit.code();
                        eprintln!("{}", text::collector_fallback_notice(code));
                        self.switch_collector(&fallback_exe, Some(code), now);
                        continue;
                    }
                }
                if let Some(problem) = &self.problem {
                    fail(problem);
                }
                if !exit.success() || self.stop_by.is_none() {
                    fail(&text::collector_exited(
                        exit.code(),
                        &self.collector.status(&self.board),
                    ));
                }
                return;
            }
            let deadline = if let Some(stop_by) = self.stop_by {
                if Instant::now() >= stop_by {
                    fail(
                        self.problem
                            .as_deref()
                            .unwrap_or_else(|| text::collector_stop_timeout()),
                    );
                }
                self.next_status.min(stop_by)
            } else {
                let next = self.next_status.min(self.next_frame).min(self.next_lookup);
                self.board.next_deadline().map_or(next, |due| due.min(next))
            };
            if !backlog {
                wait_until(deadline, timer.as_ref());
            }
        }
    }

    /// Returns true when a bounded drain yielded, so we service messages and continue without
    /// sleeping. A quiet stream does not trigger GUI serialization or rebuild the widgets.
    fn tick(&mut self, mut place: bool) -> bool {
        let mut publish = false;
        while let Ok(command) = self.commands.try_recv() {
            let is_feed = matches!(
                command,
                Command::FeedEntry(_)
                    | Command::FeedState(_)
                    | Command::FeedFallback(_)
                    | Command::FeedExit(_)
            );
            let allowed_while_stopping = is_feed || matches!(command, Command::Stop | Command::Quit);
            if self.stop_by.is_none() || allowed_while_stopping {
                if !is_feed {
                    place = true;
                }
                publish |= self.apply(command);
            }
        }
        let now = Instant::now();
        if self.stop_by.is_none() && now >= self.next_lookup {
            self.next_lookup = now + LOOKUP;
            let changed = self.lookup(now);
            place |= changed;
            publish |= changed;
        }

        let status_due = now >= self.next_status;
        let board_due = self.board.next_deadline().is_some_and(|due| now >= due);
        let mut entry = if self.collector.is_external() {
            if status_due
                || board_due
                || self.collector.has_pending_external_events()
                || self.collector.input_drained()
            {
                let had_tiles = self.board.placement().is_some();
                let changed = self.collector.poll(&mut self.board, now);
                if self.fallback_code.is_some() && self.collector.has_state() {
                    self.fallback_code = None;
                    self.rebuild = true;
                    publish = true;
                }
                self.hide_lost_tiles(had_tiles);
                publish |= changed;
                self.rebuild |= changed;
            }
            self.collector.next_entry()
        } else {
            let entry = self.collector.next_entry();
            if status_due || board_due || entry.is_some() || self.collector.input_drained() {
                let had_tiles = self.board.placement().is_some();
                let changed = self.collector.poll(&mut self.board, now);
                if self.fallback_code.is_some() && self.collector.has_state() {
                    self.fallback_code = None;
                    self.rebuild = true;
                    publish = true;
                }
                self.hide_lost_tiles(had_tiles);
                publish |= changed;
                self.rebuild |= changed;
            }
            entry
        };

        let mut count = 0;
        let mut backlog = false;
        while let Some(result) = entry {
            publish = !self.handle_entry_result(result, now, true);
            count += 1;
            if count == LIVE_BATCH || now.elapsed() >= LIVE_BUDGET {
                backlog = true;
                break;
            }
            if self.collector.is_external() {
                let had_tiles = self.board.placement().is_some();
                let changed = self.collector.poll(&mut self.board, now);
                self.hide_lost_tiles(had_tiles);
                publish |= changed;
                self.rebuild |= changed;
            }
            entry = self.collector.next_entry();
        }
        if self.board.finish_observations() {
            self.rebuild = true;
            publish = true;
        }
        let delayed = self.board.check_freshness(now, self.problem.is_some());
        let expired = self.board.expire(now);
        if delayed || expired {
            self.rebuild |= self.paused.is_none();
            publish = true;
        }
        if publish {
            self.emit_live();
        }

        let frame_due = now >= self.next_frame;
        if self.stop_by.is_none() {
            let moved = self.follow_mouse();
            if frame_due || place || moved || delayed || expired {
                self.place();
            }
        }
        let finished = Instant::now();
        if frame_due {
            self.next_frame =
                next_tick(self.next_frame, interval(self.config.refresh_hz), finished);
        }
        if status_due {
            let period = if self.stop_by.is_some() {
                STOP_POLL
            } else {
                interval(self.config.sample_hz)
            };
            self.next_status = next_tick(self.next_status, period, finished);
        }
        backlog
    }

    /// A phase barrier must unmap old heads even at 1 Hz, without repainting the other widgets.
    fn hide_lost_tiles(&mut self, had_tiles: bool) {
        if had_tiles
            && self.board.placement().is_none()
            && let Some(game) = &mut self.game
        {
            for (_, window) in &mut game.heads {
                window.hide();
            }
        }
    }

    /// Applies one decoded capture entry or records a fatal read error identically in normal
    /// ticks and pre-switch drains so command batching never changes parse-error behavior.
    fn handle_entry_result(
        &mut self,
        result: io::Result<capture::Entry>,
        now: Instant,
        clear_fallback_notice: bool,
    ) -> bool {
        match result {
            Ok(entry) => {
                if clear_fallback_notice {
                    self.fallback_code = None;
                }
                let had_tiles = self.board.placement().is_some();
                self.board.observe(entry, now);
                self.hide_lost_tiles(had_tiles);
                self.rebuild |= self.paused.is_none();
                // The launcher's per-observation history must not be limited by refreshHz.
                self.emit_live();
                true
            }
            Err(error) => {
                self.problem = Some(text::cannot_read_capture(error));
                self.stop(None);
                false
            }
        }
    }

    /// Drains any remaining state/snapshot items from the current collector before replacing it
    /// (preventing batched Linux `feed-*` tail frames from being dropped on `feed-fallback`).
    /// Returns `false` if a corrupt entry triggered `stop()`, aborting the fallback switch.
    fn drain_collector_for_switch(&mut self, now: Instant) -> bool {
        let mut publish = false;
        loop {
            let had_tiles = self.board.placement().is_some();
            let polled = self.collector.poll(&mut self.board, now);
            self.hide_lost_tiles(had_tiles);
            if polled {
                publish = true;
                self.rebuild = true;
            }
            let Some(result) = self.collector.next_entry() else {
                if !self.collector.has_pending_external_events() {
                    break;
                }
                continue;
            };
            if self.handle_entry_result(result, now, false) {
                publish = false;
            } else {
                publish = true;
                break;
            }
        }
        if self.board.finish_observations() {
            self.rebuild = true;
            publish = true;
        }
        if publish {
            self.emit_live();
        }
        self.stop_by.is_none()
    }

    /// Replaces the current collector with a fallback executable after the old collector has been
    /// cleanly drained, retiring any paused/unpublished round observation into GUI history and
    /// resetting per-process board watermarks while preserving monotonic GUI rounds/revisions.
    fn switch_collector(
        &mut self,
        exe: &std::path::Path,
        fallback_code: Option<Option<i32>>,
        _now: Instant,
    ) {
        self.board.retire_for_switch();
        self.emit_live();
        if let Some(cf) = self.camera_file.take() {
            cf.invalidate();
        }
        self.camera_link.invalidate();
        let had_tiles = self.board.placement().is_some();
        self.board = self.board.next_collector();
        self.live_output.on_collector_switch();
        self.hide_lost_tiles(had_tiles);
        let tid = self.thread_id;
        self.collector = Collector::spawn(
            exe,
            &self.output,
            &self.config,
            self.camera_token,
            self.allow_uac,
            move || {
                wake(tid);
            },
        )
        .unwrap_or_else(|error| fail(&text::cannot_start(exe, error)));
        self.live_output
            .set_collector_kind(Some(collector_kind_for_exe(exe, self.wine)));
        self.fallback_code = fallback_code;
        self.rebuild = true;
        self.emit_live();
    }

    fn stop(&mut self, reason: Option<&str>) {
        if self.stop_by.is_some() {
            return;
        }
        if let Some(reason) = reason {
            eprintln!("{reason}");
        }
        let now = Instant::now();
        self.stop_by = Some(now + STOP_GRACE);
        self.next_status = now;
        // A child already exiting may have closed stdin; drain both output pipes before judging it.
        if let Err(error) = self.collector.control(STOP)
            && error.kind() != io::ErrorKind::BrokenPipe
            && self.problem.is_none()
        {
            self.problem = Some(text::cannot_control_collector(error));
        }
    }

    fn configure(&mut self, config: Config) {
        let sent = config
            .collector_changes(&self.config)
            .try_for_each(|byte| self.collector.control(byte));
        if let Err(error) = sent {
            self.problem = Some(text::cannot_control_collector(error));
            self.stop(None);
            return;
        }
        let now = Instant::now();
        if config.sample_hz != self.config.sample_hz {
            self.next_status = now;
        }
        if config.camera_hz != self.config.camera_hz {
            self.camera_link.set_hz(config.camera_hz);
            if let Some(cf) = &self.camera_file {
                cf.set_hz(config.camera_hz);
            }
        }
        self.camera_link.set_enabled(config.widgets.heads.enabled);
        if let Some(cf) = &self.camera_file {
            cf.set_enabled(config.widgets.heads.enabled);
        }
        if config.refresh_hz != self.config.refresh_hz {
            self.next_frame = now;
        }
        self.rebuild |= config.widgets != self.config.widgets;
        self.board.set_keep(keep(&config));
        self.config = config;
    }

    /// True when the GUI needs a snapshot after reconciling any queued collector input.
    fn apply(&mut self, command: Command) -> bool {
        match command {
            Command::Lang(lang) => {
                text::set_lang(lang);
                self.rebuild = true;
                return true;
            }
            Command::Config(mut config) => {
                // The widget being dragged stays under the pointer.
                if let Some(drag) = &self.drag {
                    config.common_mut(drag.id).position = self.config.common(drag.id).position;
                }
                self.configure(*config);
            }
            Command::Update(update) => {
                self.layout_revision = update.revision;
                let baseline = self.drag.as_mut().map(|drag| (drag.id, &mut drag.baseline));
                let config = update.apply(&self.config, baseline);
                self.configure(config);
            }
            Command::Edit(on) => {
                self.rebuild |= self.edit != on;
                self.edit = on;
                if !on && let Some(drag) = self.drag.take() {
                    report(drag.id, self.layout_revision, drag.changes(&self.config));
                }
                if let Some(game) = &mut self.game {
                    for (_, window) in &mut game.widgets {
                        window.set_interactive(on);
                    }
                }
            }
            Command::Pause => {
                if self.paused.is_none() {
                    self.paused = Some(self.board.freeze());
                    self.rebuild = true;
                    self.emit_live();
                }
            }
            Command::Resume => {
                self.paused = None;
                self.next_status = Instant::now();
                self.rebuild = true;
                return true;
            }
            Command::FeedEntry(line) => {
                if self.collector.is_external() {
                    self.collector.push_external_entry(&line);
                }
            }
            Command::FeedState(line) => {
                if self.collector.is_external() {
                    self.collector.push_external_state(line);
                }
            }
            Command::FeedFallback(code) => {
                if self.collector.is_external() {
                    let now = Instant::now();
                    if self.stop_by.is_some() || !self.drain_collector_for_switch(now) {
                        self.collector.mark_external_exit(code);
                    } else if code == Some(crate::protocol::EXIT_HOOK_DENIED)
                        && let Some(wine_hook) = self.wine_enhanced_fallback.take()
                    {
                        eprintln!(
                            "Native Linux hook denied; switching to Wine/Proton hook collector."
                        );
                        self.switch_collector(&wine_hook, None, now);
                        return false;
                    } else if let Some(fallback_exe) = self.fallback_collector.take() {
                        eprintln!("{}", text::collector_fallback_notice(code));
                        self.switch_collector(&fallback_exe, Some(code), now);
                        return false;
                    } else {
                        self.collector.mark_external_exit(code);
                    }
                }
            }
            Command::FeedExit(code) => {
                if self.collector.is_external() {
                    self.collector.mark_external_exit(code);
                }
            }
            Command::Stop => {
                self.stop(None);
            }
            Command::Quit => {
                self.stop(None);
                // If stdin reached EOF before a confirmed `feed-exit` arrived, mark an
                // unconfirmed failure (`None`) rather than fabricating exit code 0. A prior
                // confirmed `feed-exit 0` (or non-zero) is preserved by `mark_external_exit`.
                if self.collector.is_external() {
                    self.collector.mark_external_exit(None);
                }
            }
            Command::ShowGame => {
                // A second client may have started since we cached the widget target.
                if self.collector.notice(&self.board) != Some(capture::MULTIPLE_GAMES)
                    && let Lookup::One(hwnd) = game::find()
                {
                    game::show(hwnd);
                }
            }
        }
        false
    }

    fn fallback_notice_text(&self) -> Option<&'static str> {
        self.fallback_code.map(text::collector_fallback_notice)
    }

    fn live_phase(&self) -> (&'static str, Option<String>) {
        let raw = self
            .collector
            .notice(&self.board)
            .or_else(|| self.fallback_notice_text());
        crate::status::live_phase(
            &self.board,
            self.game.is_some(),
            self.paused.is_some(),
            raw,
            self.problem.clone(),
        )
    }

    fn emit_live(&mut self) {
        if !self.live {
            return;
        }
        let status = self.live_phase();
        self.live_output.emit(
            &mut self.board,
            self.paused.as_ref(),
            status,
            |id| text::operator(id).to_owned(),
            |line| {
                let mut out = io::stdout().lock();
                let _ = writeln!(out, "{line}").and_then(|()| out.flush());
            },
        );
    }

    /// Edit mode: a press starts a drag, the pointer moves the widget until release, and the
    /// wheel scales it. Each move or scale is reported to the GUI, which saves it.
    fn follow_mouse(&mut self) -> bool {
        let input = widget::take_input();
        let Some(game) = &self.game else {
            return false;
        };
        let mut changed = !input.is_empty();
        let find = |hwnd: HWND| {
            game.widgets
                .iter()
                .find(|(_, window)| window.hwnd() == hwnd)
        };
        let move_to = |drag: &mut Drag, point: (i32, i32), config: &mut Config| {
            let size = game
                .widgets
                .iter()
                .find(|(id, _)| *id == drag.id)
                .and_then(|(_, window)| window.sizes());
            if let (Some(client), Some(size)) = (game::client_rect(game.hwnd), size) {
                let client = Rect::from(client);
                let frame = game::visible_frame(game.hwnd).unwrap_or(client);
                if let Some(position) = drag.move_to(point, size, client, frame) {
                    config.common_mut(drag.id).position = position;
                    return true;
                }
            }
            false
        };
        for input in input {
            match input {
                Input::Press(hwnd, offset) if self.edit => {
                    if let Some((id, window)) = find(hwnd) {
                        self.drag = Some(Drag::new(
                            *id,
                            self.config.common(*id).position,
                            window.at(),
                            offset,
                        ));
                    }
                }
                Input::Release(point) => {
                    if let Some(mut drag) = self.drag.take() {
                        if let Some(point) = point {
                            move_to(&mut drag, point, &mut self.config);
                        }
                        report(drag.id, self.layout_revision, drag.changes(&self.config));
                    }
                }
                Input::Wheel(hwnd, delta) if self.edit => {
                    if let Some((id, window)) = find(hwnd) {
                        let common = self.config.common_mut(*id);
                        let before = common.scale;
                        common.scale = placement::wheel_scale(
                            before,
                            delta,
                            self.base,
                            window.compact_width(),
                        );
                        if common.scale != before {
                            self.rebuild = true;
                            report(*id, self.layout_revision, [("scale", common.scale)]);
                        }
                    }
                }
                Input::Press(..) | Input::Wheel(..) => {}
            }
        }
        if let Some(drag) = &mut self.drag
            && let Some(cursor) = game::cursor()
        {
            changed |= move_to(drag, (cursor.x, cursor.y), &mut self.config);
        }
        changed
    }

    /// True when a game window appeared, disappeared or was replaced.
    fn lookup(&mut self, now: Instant) -> bool {
        if self
            .game
            .as_ref()
            .is_some_and(|game| game::is_alive(game.hwnd))
        {
            return false;
        }
        let had_game = self.game.take().is_some();
        self.drag = None;
        match game::find() {
            Lookup::One(hwnd) => {
                self.missing_since = None;
                let widgets = WidgetId::PLACED
                    .into_iter()
                    .map(|id| {
                        let mut window = Window::create()?;
                        window.set_interactive(self.edit);
                        Ok((id, window))
                    })
                    .collect::<io::Result<_>>()
                    .unwrap_or_else(|error| fail(&text::cannot_create_widget(error)));
                let ghost = Window::create()
                    .unwrap_or_else(|error| fail(&text::cannot_create_widget(error)));
                self.game = Some(Game {
                    hwnd,
                    widgets,
                    ghost,
                    heads: Vec::new(),
                    covered: Vec::new(),
                });
                self.seen_game = true;
                self.rebuild = true;
            }
            Lookup::Many => self.missing_since = None,
            Lookup::None if self.seen_game || self.wine => {
                let since = *self.missing_since.get_or_insert(now);
                let limit = if self.seen_game { GAME_GONE } else { GAME_WAIT };
                if now - since >= limit {
                    self.stop(Some(if self.seen_game {
                        text::game_closed()
                    } else {
                        text::no_game_window()
                    }));
                }
            }
            Lookup::None => {}
        }
        had_game || self.game.is_some()
    }

    fn place(&mut self) {
        let board = self.paused.as_ref().unwrap_or(&self.board);
        let Some(game) = &mut self.game else {
            return;
        };
        // On Windows, losing focus does not hide the widgets. If the game is no longer
        // in the Z order, there is no reliable cover to apply to any widget this tick.
        let visible = !self.hidden
            && if self.wine {
                self.edit || game::is_foreground(game.hwnd)
            } else {
                game::is_on_screen(game.hwnd)
            };
        let client = visible
            .then(|| game::client_rect(game.hwnd))
            .flatten()
            .filter(|_| self.wine || game::covering(game.hwnd, &mut game.covered));
        let Some(client) = client else {
            let widgets = game.widgets.iter_mut().map(|(_, window)| window);
            for window in widgets.chain(game.heads.iter_mut().map(|(_, window)| window)) {
                window.hide();
            }
            game.ghost.hide();
            return;
        };
        let base = ((client.bottom - client.top) as f32 / 1080.0).clamp(0.75, 3.0);
        let docked = WidgetId::PLACED.into_iter().any(|id| {
            let common = self.config.common(id);
            common.enabled && common.position.dock != config::Dock::Inside
        });
        let space = docked.then(|| game::dock_space(game.hwnd)).flatten();
        let wine = self.wine;
        let fit = |id, natural: Option<&Picture>| match (space, natural) {
            (Some(area), Some(picture)) => area
                .compact_widths(self.config.common(id).position.dock, picture.width)
                .map(|limit| {
                    limit.and_then(|w| if wine { floor_wine_limit(w) } else { Some(w) })
                }),
            _ => [None; 2],
        };
        // A horizontal drag or a game window move may change the available width
        // without changing the board. Repaint only when the layout actually changes.
        let resized = game.widgets.iter().any(|(id, window)| {
            fit(*id, window.natural.as_ref())
                != window
                    .compact
                    .each_ref()
                    .map(|p| p.as_ref().map(|p| p.width))
        });
        let client_width = (client.right - client.left).max(96);
        if self.rebuild || base != self.base || resized || client_width != self.client_width {
            self.rebuild = false;
            self.base = base;
            self.client_width = client_width;
            let fallback_notice = self.fallback_code.map(text::collector_fallback_notice);
            let notice = self.collector.notice(&self.board).or(fallback_notice);
            let phase = crate::status::phase(
                &self.board,
                true,
                self.paused.is_some(),
                notice,
                self.problem.is_some(),
            );
            let status = crate::status::display_notice(
                board,
                self.paused.is_some(),
                self.problem.as_deref(),
                notice,
            )
            .unwrap_or_else(|| {
                if self.collector.notice(&self.board).is_none()
                    && let Some(fallback) = fallback_notice
                {
                    fallback.to_owned()
                } else {
                    self.collector.status(&self.board).into_owned()
                }
            });
            let status_dot = Some(match phase {
                _ if self.problem.is_some() => config::Rgba::rgb(255, 107, 107),
                "live" => config::Rgba::rgb(46, 229, 157),
                "error" => config::Rgba::rgb(255, 107, 107),
                "paused" | "battlePaused" | "spectating" | "uncertain" | "stalled" | "delayed" => {
                    config::Rgba::rgb(255, 183, 77)
                }
                "starting" | "syncing" => config::Rgba::rgb(79, 195, 247),
                _ => config::Rgba::rgb(144, 164, 174),
            });
            let scene = Scene {
                config: &self.config,
                board: if self.edit && board.is_empty() {
                    &self.sample
                } else {
                    board
                },
                edit: self.edit,
                wine: self.wine,
                status: &status,
                status_dot,
            };
            for (id, window) in &mut game.widgets {
                let mut natural = scene.picture(*id, base, None, &mut self.painter);
                // A narrow game window can need the same two-column footer as a narrow dock.
                if *id == WidgetId::Curve
                    && natural.as_ref().is_some_and(|p| p.width > client_width)
                {
                    let max_w = if self.wine {
                        floor_wine_limit(client_width).unwrap_or(client_width)
                    } else {
                        client_width
                    };
                    natural = scene.picture(*id, base, Some(max_w), &mut self.painter);
                }
                let compact = fit(*id, natural.as_ref()).map(|limit| {
                    limit.and_then(|width| scene.picture(*id, base, Some(width), &mut self.painter))
                });
                window.set_layout(natural, compact);
            }
            let labels = scene.heads(base, &mut self.painter);
            while game.heads.len() < labels.len() {
                let window = Window::create()
                    .unwrap_or_else(|error| fail(&text::cannot_create_widget(error)));
                game.heads.push((None, window));
            }
            let mut labels = labels.into_iter();
            for (unit, window) in &mut game.heads {
                let (tile, picture) = labels.next().unzip();
                window.set(picture);
                *unit = tile;
            }
        }
        // Under Wine, xwayland-satellite attaches a newly mapped popup to the X11 window the
        // pointer last entered (else the last focused one), so a widget is mapped only with the
        // pointer on the game; once mapped it stays attached until it is hidden again.
        let may_map = !self.wine || game::cursor_in(&client);
        let targets = placement::targets(
            client.into(),
            space,
            game.widgets.iter().filter_map(|(id, window)| {
                let sizes = window.sizes().filter(|_| window.is_shown() || may_map)?;
                Some((*id, self.config.common(*id).position, sizes))
            }),
        );
        let mut preview = None;
        for (id, window) in &mut game.widgets {
            let Some(target) = targets[*id as usize] else {
                window.hide();
                continue;
            };
            window.select_compact(target.compact);
            let target = target.at;
            let held = self.wine && self.drag.as_ref().is_some_and(|drag| drag.id == *id);
            let at = if held {
                preview = window.content().cloned().map(|picture| (picture, target));
                window.at()
            } else {
                target
            };
            if let Err(error) = window.show(&mut self.painter, at, &game.covered) {
                fail(&text::cannot_draw_widget(error));
            }
        }
        // The held widget's copy shows where it will land.
        let (picture, at) = preview.unzip();
        game.ghost.set(picture);
        if let Err(error) = game
            .ghost
            .show(&mut self.painter, at.unwrap_or_default(), &[])
        {
            fail(&text::cannot_draw_widget(error));
        }
        // Read after painting: head windows can move even when every picture is unchanged.
        let heads = &self.config.widgets.heads;
        let lift = f64::from(heads.offset_y * base * heads.scale);
        let camera =
            board
                .keyed_placement()
                .filter(|_| heads.enabled)
                .and_then(|(key, placement)| {
                    Camera::battle(
                        placement,
                        board.local_seat(),
                        self.camera_file
                            .as_ref()
                            .map(|cf| cf.latest(*key))
                            .unwrap_or_else(|| self.camera_link.latest(*key)),
                        client.right - client.left,
                        client.bottom - client.top,
                    )
                });
        for (unit, window) in &mut game.heads {
            let (Some(unit), Some(camera), Some((width, height))) =
                (unit.as_ref(), camera.as_ref(), window.size())
            else {
                window.hide();
                continue;
            };
            if !(window.is_shown() || may_map) {
                continue;
            }
            let Some(spot) = camera.spot(unit) else {
                window.hide();
                continue;
            };
            let bottom = spot.y - spot.tile * HEAD_HEIGHT - lift;
            let at = (
                client.left + (spot.x - f64::from(width) / 2.0).round() as i32,
                client.top + bottom.round() as i32 - height,
            );
            if let Err(error) = window.show(&mut self.painter, at, &game.covered) {
                fail(&text::cannot_draw_widget(error));
            }
        }
    }

    /// A modal tray menu would suspend snapshot delivery and prevent EOF from flushing the
    /// collector until the user clicked somewhere. Keep its handle until WM_UNINITMENUPOPUP.
    fn menu(&self, controller: HWND) -> Option<Popup> {
        let toggle = wide(if self.hidden {
            text::show_overlay()
        } else {
            text::hide_overlay()
        });
        let exit = wide(text::exit());
        let info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE,
            dwStyle: MNS_MODELESS,
            ..Default::default()
        };
        // SAFETY: Popup owns the handle; AppendMenuW copies the strings before they go away.
        unsafe {
            let handle = CreatePopupMenu();
            if handle.is_null() {
                return None;
            }
            let menu = Popup(handle);
            if SetMenuInfo(handle, &info) == 0
                || AppendMenuW(handle, MF_STRING, MENU_TOGGLE as usize, toggle.as_ptr()) == 0
                || AppendMenuW(handle, MF_STRING, MENU_EXIT as usize, exit.as_ptr()) == 0
            {
                return None;
            }
            let mut cursor = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cursor);
            // Required so the menu closes when the user clicks elsewhere.
            SetForegroundWindow(controller);
            let shown = TrackPopupMenu(
                handle,
                TPM_RIGHTBUTTON,
                cursor.x,
                cursor.y,
                0,
                controller,
                null(),
            );
            PostMessageW(controller, WM_NULL, 0, 0);
            (shown != 0).then_some(menu)
        }
    }
}

struct Popup(HMENU);

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: This is the menu returned by CreatePopupMenu, owned only by this guard.
        unsafe { DestroyMenu(self.0) };
    }
}

fn wait_until(deadline: Instant, timer: Option<&OwnedHandle>) {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return;
    }
    if let Some(timer) = timer {
        let handle = timer.as_raw_handle();
        // Negative 100 ns units specify a relative time. Round up, never poll-spin for a fraction.
        let due = -(left.as_nanos().div_ceil(100) as i64);
        // SAFETY: The timer and its handle live through the wait; no callback is installed.
        unsafe {
            if SetWaitableTimer(handle, &due, 0, None, null(), 0) != 0 {
                MsgWaitForMultipleObjects(1, &handle, 0, INFINITE, QS_ALLINPUT);
                return;
            }
        }
    }
    let ms = left.as_nanos().div_ceil(1_000_000) as u32;
    // SAFETY: With zero handles the wait only observes input and the timeout.
    unsafe { MsgWaitForMultipleObjects(0, null(), 0, ms, QS_ALLINPUT) };
}

fn collector_kind_for_exe(exe: &std::path::Path, wine: bool) -> &'static str {
    let name = exe.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name.eq_ignore_ascii_case(crate::protocol::COLLECTOR_EXE) {
        "readonly"
    } else if name.eq_ignore_ascii_case(crate::protocol::ENHANCED_COLLECTOR_EXE) {
        if wine { "wineHook" } else { "hook" }
    } else {
        "custom"
    }
}

const WINE_DIM_STEP: i32 = 30;

/// Floors a constrained dock/client width limit down to a multiple of `WINE_DIM_STEP` so compact
/// docked widgets stay `<= free[side]` and never trigger perpetual rebuilds against `fit()`.
fn floor_wine_limit(width: i32) -> Option<i32> {
    let aligned = (width / WINE_DIM_STEP) * WINE_DIM_STEP;
    (aligned >= 96).then_some(aligned)
}

/// Aligns layered-window dimensions to multiples of 30 px under Wine so common fractional Wayland
/// scales (`1.0×`, `1.25×`, `1.5×`, `2.0×`, `2.5×`, `3.0×` in Niri/`xwayland-satellite`) map to
/// exact integer viewports without 1-pixel `ConfigureNotify` ping-pong resizes or DMA-BUF
/// stride/height mismatches, while also absorbing minor digit-width jitter.
fn align_wine_picture(picture: &mut Picture) {
    let old_width = picture.width;
    let new_width = ((old_width.max(1) + WINE_DIM_STEP - 1) / WINE_DIM_STEP) * WINE_DIM_STEP;
    let new_height = ((picture.height.max(1) + WINE_DIM_STEP - 1) / WINE_DIM_STEP) * WINE_DIM_STEP;
    if new_width != old_width {
        for op in &mut picture.ops {
            if let view::Op::Fill(rect, _) = op
                && rect.right == old_width
            {
                rect.right = new_width;
            }
        }
    }
    picture.width = new_width;
    picture.height = new_height;
}

/// What the widgets are built from.
struct Scene<'a> {
    config: &'a Config,
    board: &'a Board,
    edit: bool,
    wine: bool,
    status: &'a str,
    status_dot: Option<config::Rgba>,
}

impl Scene<'_> {
    /// A widget's picture; `None` while it is off or has nothing to show. In edit mode every
    /// widget that is on shows, marked with its name.
    fn picture(
        &self,
        id: WidgetId,
        base: f32,
        width: Option<i32>,
        painter: &mut Painter,
    ) -> Option<Picture> {
        let common = self.config.common(id);
        if !common.enabled {
            return None;
        }
        let scale = base * common.scale;
        let scale = width.map_or(scale, |w| scale.min(placement::compact_scale(w)));
        let widgets = &self.config.widgets;
        let any = self.edit || !self.board.is_empty();
        let mut picture = match id {
            WidgetId::Meter => any.then(|| match width {
                Some(_) => view::fitted_meter(self.board, &widgets.meter, scale, width, painter),
                None => view::meter(self.board, &widgets.meter, scale, painter),
            }),
            WidgetId::Status => Some(view::status(
                self.status,
                &widgets.status,
                scale,
                self.status_dot,
                width,
                painter,
            )),
            WidgetId::Curve => {
                any.then(|| view::curve(self.board, &widgets.curve, scale, width, painter))
            }
        }?;
        picture.background = config::Rgba::or(&common.background, config::Rgba::rgb(16, 20, 24));
        picture.opacity = (common.opacity * 255.0).round() as u8;
        if self.edit {
            view::decorate(
                &mut picture,
                text::widget(id),
                scale,
                width.is_some(),
                painter,
            );
        }
        if self.wine {
            align_wine_picture(&mut picture);
        }
        Some(picture)
    }

    /// Labels for deployed operators that have figures this round, with the tiles they stand on.
    fn heads(&self, base: f32, painter: &mut Painter) -> Vec<(UnitTile, Picture)> {
        let cfg = &self.config.widgets.heads;
        if !cfg.enabled {
            return Vec::new();
        }
        self.board
            .head_targets()
            .into_iter()
            .filter_map(|(unit, row, copies)| {
                let mut picture = view::head(&row, cfg, base * cfg.scale, copies, painter)?;
                picture.background =
                    config::Rgba::or(&cfg.background, config::Rgba::rgb(16, 20, 24));
                picture.opacity = (cfg.opacity * 255.0).round() as u8;
                if self.wine {
                    align_wine_picture(&mut picture);
                }
                Some((unit, picture))
            })
            .collect()
    }
}

/// Reports only what the gesture changed; nothing reads stdout when the overlay runs alone.
fn report(id: WidgetId, revision: u64, changes: impl IntoIterator<Item = (&'static str, f32)>) {
    if let Some(message) = config::layout_message(id, revision, changes) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{message}").and_then(|()| out.flush());
    }
}

struct Tray(NOTIFYICONDATAW);

impl Tray {
    fn add(window: HWND) -> Option<Self> {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY_MESSAGE,
            // SAFETY: Loads a stock icon; no module handle is needed.
            hIcon: unsafe { LoadIconW(null_mut(), IDI_APPLICATION) },
            ..Default::default()
        };
        for (slot, unit) in data.szTip.iter_mut().zip(CAPTION.encode_utf16()) {
            *slot = unit;
        }
        // SAFETY: `data` is fully initialized and NUL-terminated.
        (unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0).then_some(Self(data))
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: Removes the icon added in `add`.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &self.0) };
    }
}

fn controller_window() -> io::Result<HWND> {
    let class = wide("ArknightsDamageOverlayController");
    let caption = wide(CAPTION);
    // SAFETY: Null selects this executable's module.
    let instance = unsafe { GetModuleHandleW(null()) };
    let window_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(controller_proc),
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    // SAFETY: The class structure and strings outlive the calls; the window is never shown.
    let hwnd = unsafe {
        if RegisterClassExW(&window_class) == 0 {
            return Err(io::Error::last_os_error());
        }
        CreateWindowExW(
            0,
            class.as_ptr(),
            caption.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(hwnd)
}

unsafe extern "system" fn controller_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_UNINITMENUPOPUP {
        MENU_CLOSED.set(true);
        return 0;
    }
    if msg == WM_COMMAND && l == 0 && matches!(w as i32, MENU_TOGGLE | MENU_EXIT) {
        TRAY_COMMAND.set(w as i32);
        return 0;
    }
    if msg == TRAY_MESSAGE {
        if matches!(
            (l & 0xFFFF) as u32,
            WM_LBUTTONUP | WM_RBUTTONUP | WM_CONTEXTMENU
        ) {
            TRAY_CLICKED.set(true);
        }
        return 0;
    }
    // SAFETY: Forwarding the arguments Windows passed in.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn single_instance() -> OwnedHandle {
    let name = wide("Local\\ArknightsDamageOverlay");
    // SAFETY: The name is NUL-terminated; the last error is read right after the call.
    unsafe {
        SetLastError(0);
        let handle = CreateMutexW(null(), 0, name.as_ptr());
        let error = GetLastError();
        if handle.is_null() {
            fail(&text::cannot_create_mutex(io::Error::from_raw_os_error(
                error as i32,
            )));
        }
        let handle = OwnedHandle::from_raw_handle(handle);
        if error == ERROR_ALREADY_EXISTS {
            fail(text::already_running());
        }
        handle
    }
}

fn message(text: &str, style: MESSAGEBOX_STYLE) {
    let (text, caption) = (wide(text), wide(CAPTION));
    // SAFETY: Both strings are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), caption.as_ptr(), style) };
}

/// Writes the error to stderr and exits; a running collector ends with the job handle. A launcher
/// reading stderr (the GUI) shows the error and must see the exit at once, so the message box is
/// only for runs whose stderr goes nowhere, such as a double-click.
fn fail(text: &str) -> ! {
    eprintln!("{text}");
    // SAFETY: Only queries the type of this process's stderr handle; a missing handle is UNKNOWN.
    if unsafe { GetFileType(io::stderr().as_raw_handle()) } == FILE_TYPE_UNKNOWN {
        message(text, MB_OK | MB_ICONERROR);
    }
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_and_missed_frames_do_not_add_a_full_period_or_build_a_backlog() {
        let start = Instant::now();
        let period = Duration::from_millis(40);
        for (finished, next) in [(0, 40), (9, 40), (40, 80), (111, 120)] {
            assert_eq!(
                next_tick(start, period, start + Duration::from_millis(finished)),
                start + Duration::from_millis(next)
            );
        }
    }
}
