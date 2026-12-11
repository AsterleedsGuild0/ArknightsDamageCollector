//! Process lifetime, the message loop, edit mode and the tray icon. Single-threaded apart from
//! the reader of commands on stdin: the loop wakes on window messages or every `FRAME_MS`
//! milliseconds to follow the game window.
use crate::{
    camera::Camera,
    capture::{self, Board, Tail, UnitTile},
    collector::Collector,
    config::{self, Config, WidgetId},
    game::{self, Lookup},
    names,
    options::{self, Command},
    paint::Painter,
    text,
    view::{self, Picture, Rect},
    wide,
    widget::{self, Input, Window},
};
use std::{
    cell::Cell,
    collections::HashMap,
    env, fs,
    io::{self, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, SetLastError, WPARAM,
    },
    Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType},
    System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        Shell::{
            NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
            DispatchMessageW, GetCursorPos, IDI_APPLICATION, LoadIconW, MB_ICONERROR, MB_OK,
            MESSAGEBOX_STYLE, MF_STRING, MSG, MessageBoxW, MsgWaitForMultipleObjects, PM_REMOVE,
            PeekMessageW, PostMessageW, QS_ALLINPUT, RegisterClassExW, SetForegroundWindow,
            TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP,
            WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL, WM_QUIT, WM_RBUTTONUP, WNDCLASSEXW,
            WS_OVERLAPPED,
        },
    },
};

const CAPTION: &str = "Arknights Damage Overlay";
const COLLECTOR_EXE: &str = "arknights-damage-collector.exe";
const TRAY_MESSAGE: u32 = WM_APP + 1;
const FRAME_MS: u32 = 50;
const POLL: Duration = Duration::from_millis(250);
const LOOKUP: Duration = Duration::from_millis(500);
const GAME_GONE: Duration = Duration::from_secs(5);
/// Without a tray under Wine, an overlay that never finds the game would linger; it exits instead.
const GAME_WAIT: Duration = Duration::from_secs(60);
const MENU_TOGGLE: i32 = 1;
const MENU_EXIT: i32 = 2;
/// The scale changes by this factor per wheel notch in edit mode.
const WHEEL_STEP: f32 = 1.1;
/// How far above its health bar a label goes, in tile widths there: about an operator's height.
const HEAD_HEIGHT: f64 = 1.3;

thread_local! {
    static TRAY_CLICKED: Cell<bool> = const { Cell::new(false) };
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
    let collector_exe = match &options.collector {
        Some(path) => path.clone(),
        None => env::current_exe()
            .map(|exe| exe.with_file_name(COLLECTOR_EXE))
            .unwrap_or_else(|error| fail(&text::cannot_locate_program(error))),
    };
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

    let not_before = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
        .saturating_sub(1_000_000_000);
    let collector = Collector::spawn(&collector_exe, &output, options.allow_uac)
        .unwrap_or_else(|error| fail(&text::cannot_start(&collector_exe, error)));
    let now = Instant::now();
    let mut app = App {
        commands: commands(),
        wine,
        live: options.live,
        paused: false,
        live_revision: 0,
        last_live_key: String::new(),
        output,
        not_before,
        collector,
        tail: None,
        problem: None,
        board: Board::new(keep(&config)),
        sample: Board::sample(),
        config,
        layout_revision: 0,
        edit: false,
        drag: None,
        painter,
        game: None,
        base: 0.0,
        rebuild: true,
        hidden: false,
        seen_game: false,
        missing_since: None,
        next_poll: now,
        next_lookup: now,
        quit: false,
    };
    app.emit_live();
    app.run(controller);
}

/// How long a battle's damage stays after it ends; `None` until the next battle starts.
fn keep(config: &Config) -> Option<Duration> {
    (config.keep_seconds > 0).then(|| Duration::from_secs(config.keep_seconds.into()))
}

/// Commands from stdin (`options::command`), read on their own thread so the loop never blocks
/// on them. The GUI sends them while the overlay runs.
fn commands() -> Receiver<Command> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            match options::command(&line) {
                Some(Ok(command)) => {
                    if sender.send(command).is_err() {
                        break;
                    }
                }
                Some(Err(error)) => eprintln!("{}", text::invalid_config(error)),
                None => {}
            }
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

/// A widget following the pointer in edit mode, held at `offset` from its top-left corner.
/// Under Wine its window stays where it was pressed while a copy follows the pointer, and it
/// moves once on release: Xwayland places the pointer at the window under it plus the
/// pointer's place in that window, so a window moving under a held button moves the pointer
/// it reports, and the widget ran far ahead of the mouse.
struct Drag {
    id: WidgetId,
    offset: (i32, i32),
    baseline: (f32, f32),
}

impl Drag {
    fn changes(&self, config: &Config) -> impl Iterator<Item = (&'static str, f32)> {
        let common = config.common(self.id);
        [
            ("x", self.baseline.0, common.x),
            ("y", self.baseline.1, common.y),
        ]
        .into_iter()
        .filter_map(|(key, before, after)| (before != after).then_some((key, after)))
    }
}

struct App {
    commands: Receiver<Command>,
    wine: bool,
    live: bool,
    paused: bool,
    live_revision: u64,
    last_live_key: String,
    output: PathBuf,
    not_before: u128,
    collector: Collector,
    tail: Option<Tail>,
    /// A capture read failure, shown instead of the collector status until reading recovers.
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
    rebuild: bool,
    hidden: bool,
    seen_game: bool,
    missing_since: Option<Instant>,
    next_poll: Instant,
    next_lookup: Instant,
    quit: bool,
}

impl App {
    fn run(&mut self, controller: Option<HWND>) {
        let mut message = MSG::default();
        while !self.quit {
            // SAFETY: No handles to wait on; returns on input or after FRAME_MS.
            unsafe { MsgWaitForMultipleObjects(0, null(), 0, FRAME_MS, QS_ALLINPUT) };
            // SAFETY: `message` is a valid out pointer for the whole loop.
            while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                if message.message == WM_QUIT {
                    self.quit = true;
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if TRAY_CLICKED.replace(false)
                && let Some(controller) = controller
            {
                self.menu(controller);
            }
            if !self.quit {
                self.tick(Instant::now());
            }
        }
    }

    fn tick(&mut self, now: Instant) {
        while let Ok(command) = self.commands.try_recv() {
            self.apply(command);
        }
        if now >= self.next_poll {
            self.next_poll = now + POLL;
            if self.collector.poll() {
                // Without the collector there is nothing to show; a launcher (the GUI) shows why
                // it ended and can start again.
                fail(self.collector.status());
            }
            if !self.paused {
                if let Some(phase) = self.collector.phase() {
                    self.board.follow(phase, now);
                }
                if self.tail.is_none() {
                    self.problem = match capture::find_capture(
                        &self.output,
                        self.collector.id(),
                        self.not_before,
                    ) {
                        Ok(Some(path)) => match Tail::open(&path) {
                            Ok(tail) => {
                                self.tail = Some(tail);
                                None
                            }
                            Err(error) => Some(text::cannot_open(&path, error)),
                        },
                        Ok(None) => None,
                        Err(error) => Some(text::cannot_read(&self.output, error)),
                    };
                }
                if let Some(tail) = &mut self.tail {
                    self.problem = tail
                        .poll(&mut self.board)
                        .err()
                        .map(text::cannot_read_capture);
                }
                self.board.expire(now);
            }
            self.rebuild = true;
            self.emit_live();
        }
        if now >= self.next_lookup {
            self.next_lookup = now + LOOKUP;
            self.lookup(now);
            self.emit_live();
        }
        self.follow_mouse();
        self.place();
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Lang(lang) => text::set_lang(lang),
            Command::Config(mut config) => {
                // The widget being dragged stays under the pointer.
                if let Some(drag) = &self.drag {
                    let (x, y) = {
                        let current = self.config.common(drag.id);
                        (current.x, current.y)
                    };
                    let common = config.common_mut(drag.id);
                    (common.x, common.y) = (x, y);
                }
                self.board.set_keep(keep(&config));
                self.config = *config;
            }
            Command::Update(update) => {
                self.layout_revision = update.revision;
                let baseline = self.drag.as_mut().map(|drag| (drag.id, &mut drag.baseline));
                self.config = update.apply(&self.config, baseline);
                self.board.set_keep(keep(&self.config));
            }
            Command::Edit(on) => {
                self.edit = on;
                if !on {
                    self.drag = None;
                }
                if let Some(game) = &mut self.game {
                    for (_, window) in &mut game.widgets {
                        window.set_interactive(on);
                    }
                }
            }
            Command::Pause => self.paused = true,
            Command::Resume => {
                self.paused = false;
                // Consume pending lines before publishing the first resumed state.
                self.next_poll = Instant::now();
                self.rebuild = true;
                return;
            }
            Command::ShowGame => {
                if let Some(game) = &self.game {
                    game::show(game.hwnd);
                }
            }
        }
        self.rebuild = true;
        self.emit_live();
    }

    fn live_phase(&self) -> (&'static str, Option<String>) {
        if self.paused {
            return ("paused", self.problem.clone());
        }
        let raw = self.collector.status();
        let detail = self.problem.clone().or_else(|| {
            matches!(
                raw,
                "Multiple game clients detected; not selecting one."
                    | "Client or data layout unsupported; waiting for a different process."
                    | "Waiting for the authorized read-only worker."
                    | "No validated frame at this tick; nothing was written."
            )
            .then(|| text::collector_line(raw).to_owned())
        });
        let phase = match raw {
            "Client or data layout unsupported; waiting for a different process." => "error",
            "Waiting for the authorized read-only worker." => "starting",
            "Waiting for the official Windows client."
            | "Multiple game clients detected; not selecting one." => "waitingGame",
            "Waiting for a battle with operator counters." => "waitingBattle",
            "No validated frame at this tick; nothing was written." => "syncing",
            _ if self.board.phase() == Some(capture::Phase::Battle) => {
                if self.board.is_empty() {
                    "waitingDamage"
                } else if self.board.is_round_ended() {
                    "ended"
                } else {
                    "live"
                }
            }
            _ if self.board.phase() == Some(capture::Phase::Preparation) => "waitingBattle",
            _ if self.board.is_empty() => {
                if self.game.is_some() {
                    "waitingBattle"
                } else {
                    "waitingGame"
                }
            }
            _ => "live",
        };
        (phase, detail)
    }

    fn emit_live(&mut self) {
        if !self.live {
            return;
        }
        let (phase, detail) = self.live_phase();
        // Compare with revision 0 so identical snapshots do not flood stdout.
        let key = capture::live_snapshot_json(
            &self.board,
            phase,
            detail.as_deref(),
            self.paused,
            0,
            |id| text::operator(id).to_owned(),
        );
        if key == self.last_live_key {
            return;
        }
        self.last_live_key = key;
        self.live_revision += 1;
        let line = capture::live_snapshot_json(
            &self.board,
            phase,
            detail.as_deref(),
            self.paused,
            self.live_revision,
            |id| text::operator(id).to_owned(),
        );
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}").and_then(|()| out.flush());
    }

    /// Edit mode: a press starts a drag, the pointer moves the widget until release, and the
    /// wheel scales it. Each move or scale is reported to the GUI, which saves it.
    fn follow_mouse(&mut self) {
        let input = widget::take_input();
        let Some(game) = &self.game else {
            return;
        };
        let find = |hwnd: HWND| {
            game.widgets
                .iter()
                .find(|(_, window)| window.hwnd() == hwnd)
        };
        for input in input {
            match input {
                Input::Press(hwnd, offset) if self.edit => {
                    if let Some((id, _)) = find(hwnd) {
                        let common = self.config.common(*id);
                        self.drag = Some(Drag {
                            id: *id,
                            offset,
                            baseline: (common.x, common.y),
                        });
                    }
                }
                Input::Release => {
                    if let Some(drag) = self.drag.take() {
                        report(drag.id, self.layout_revision, drag.changes(&self.config));
                    }
                }
                Input::Wheel(hwnd, delta) if self.edit => {
                    if let Some(&(id, _)) = find(hwnd) {
                        let common = self.config.common_mut(id);
                        let before = common.scale;
                        common.scale = (before * WHEEL_STEP.powf(delta as f32 / 120.0))
                            .clamp(config::SCALE.0, config::SCALE.1);
                        if common.scale != before {
                            self.rebuild = true;
                            report(id, self.layout_revision, [("scale", common.scale)]);
                        }
                    }
                }
                Input::Press(..) | Input::Wheel(..) => {}
            }
        }
        let Some(drag) = &self.drag else {
            return;
        };
        let size = game
            .widgets
            .iter()
            .find(|(id, _)| *id == drag.id)
            .and_then(|(_, window)| window.size());
        if let (Some(client), Some(cursor), Some((width, height))) =
            (game::client_rect(game.hwnd), game::cursor(), size)
        {
            let common = self.config.common_mut(drag.id);
            common.x = fraction(cursor.x - drag.offset.0, client.left, client.right, width);
            common.y = fraction(cursor.y - drag.offset.1, client.top, client.bottom, height);
        }
    }

    fn lookup(&mut self, now: Instant) {
        if self
            .game
            .as_ref()
            .is_some_and(|game| game::is_alive(game.hwnd))
        {
            return;
        }
        self.game = None;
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
                    // A launcher reading stderr (the GUI) shows this as the exit reason.
                    eprintln!(
                        "{}",
                        if self.seen_game {
                            text::game_closed()
                        } else {
                            text::no_game_window()
                        }
                    );
                    self.quit = true;
                }
            }
            Lookup::None => {}
        }
    }

    fn place(&mut self) {
        let (phase, _) = self.live_phase();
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
        if self.rebuild || base != self.base {
            self.rebuild = false;
            self.base = base;
            let status = if self.paused {
                text::paused().to_owned()
            } else {
                self.problem
                    .clone()
                    .unwrap_or_else(|| text::collector_line(self.collector.status()).to_owned())
            };
            let status_dot = Some(match phase {
                "live" => config::Rgba::rgb(46, 229, 157),
                "error" => config::Rgba::rgb(255, 107, 107),
                "paused" | "stalled" | "delayed" => config::Rgba::rgb(255, 183, 77),
                "starting" | "syncing" => config::Rgba::rgb(79, 195, 247),
                _ => config::Rgba::rgb(144, 164, 174),
            });
            let scene = Scene {
                config: &self.config,
                board: if self.edit && self.board.is_empty() {
                    &self.sample
                } else {
                    &self.board
                },
                edit: self.edit,
                status: &status,
                status_dot,
            };
            for (id, window) in &mut game.widgets {
                window.set(scene.picture(*id, base, &mut self.painter));
            }
            let labels = scene.heads(base, &mut self.painter);
            while game.heads.len() < labels.len() {
                let window = Window::create()
                    .unwrap_or_else(|error| fail(&text::cannot_create_widget(error)));
                game.heads.push((None, window));
            }
            let mut labels = labels.into_iter();
            for (unit, window) in &mut game.heads {
                let label = labels.next();
                window.set(label.as_ref().map(|(_, picture)| picture.clone()));
                *unit = label.map(|(unit, _)| unit);
            }
        }
        // Under Wine, xwayland-satellite attaches a newly mapped popup to the X11 window the
        // pointer last entered (else the last focused one), so a widget is mapped only with the
        // pointer on the game; once mapped it stays attached until it is hidden again.
        let may_map = !self.wine || game::cursor_in(&client);
        let mut preview = None;
        for (id, window) in &mut game.widgets {
            let Some((width, height)) = window.size().filter(|_| window.is_shown() || may_map)
            else {
                window.hide();
                continue;
            };
            let common = self.config.common(*id);
            let target = (
                span(client.left, client.right, common.x, width),
                span(client.top, client.bottom, common.y, height),
            );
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
        // Labels follow the operators; their place is only known for maps the battle camera
        // was fitted to.
        let heads = &self.config.widgets.heads;
        let lift = f64::from(heads.offset_y * base * heads.scale);
        let camera = self.board.placement().and_then(|placement| {
            Camera::battle(
                placement,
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
            let spot = camera.spot(unit);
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

    fn menu(&mut self, controller: HWND) {
        let toggle = wide(if self.hidden {
            text::show_overlay()
        } else {
            text::hide_overlay()
        });
        let exit = wide(text::exit());
        // SAFETY: The menu is created, used and destroyed here; the strings outlive AppendMenuW.
        let choice = unsafe {
            let menu = CreatePopupMenu();
            AppendMenuW(menu, MF_STRING, MENU_TOGGLE as usize, toggle.as_ptr());
            AppendMenuW(menu, MF_STRING, MENU_EXIT as usize, exit.as_ptr());
            let mut cursor = POINT { x: 0, y: 0 };
            GetCursorPos(&mut cursor);
            // Required so the menu closes when the user clicks elsewhere.
            SetForegroundWindow(controller);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let choice = TrackPopupMenu(menu, flags, cursor.x, cursor.y, 0, controller, null());
            PostMessageW(controller, WM_NULL, 0, 0);
            DestroyMenu(menu);
            choice
        };
        match choice {
            MENU_TOGGLE => self.hidden = !self.hidden,
            MENU_EXIT => {
                // A launcher (the GUI) shows the last stderr line as the exit reason, so every
                // exit writes its own, past any earlier note such as an unreadable name table.
                eprintln!("{}", text::closed_from_tray());
                self.quit = true;
            }
            _ => {}
        }
    }
}

/// What the widgets are built from.
struct Scene<'a> {
    config: &'a Config,
    board: &'a Board,
    edit: bool,
    status: &'a str,
    status_dot: Option<config::Rgba>,
}

impl Scene<'_> {
    /// A widget's picture; `None` while it is off or has nothing to show. In edit mode every
    /// widget that is on shows, marked with its name.
    fn picture(&self, id: WidgetId, base: f32, painter: &mut Painter) -> Option<Picture> {
        let common = self.config.common(id);
        if !common.enabled {
            return None;
        }
        let scale = base * common.scale;
        let widgets = &self.config.widgets;
        let any = self.edit || !self.board.is_empty();
        let mut picture = match id {
            WidgetId::Meter => any.then(|| view::meter(self.board, &widgets.meter, scale, painter)),
            WidgetId::Status => Some(view::status(
                self.status,
                &widgets.status,
                scale,
                self.status_dot,
                painter,
            )),
            WidgetId::Curve => any.then(|| view::curve(self.board, &widgets.curve, scale, painter)),
        }?;
        picture.background = config::Rgba::or(&common.background, config::Rgba::rgb(16, 20, 24));
        picture.opacity = (common.opacity * 255.0).round() as u8;
        if self.edit {
            view::decorate(&mut picture, text::widget(id), scale, painter);
        }
        Some(picture)
    }

    /// Labels for this player's deployed operators that have figures this round, with the
    /// tiles they stand on.
    fn heads(&self, base: f32, painter: &mut Painter) -> Vec<(UnitTile, Picture)> {
        let cfg = &self.config.widgets.heads;
        let Some(placement) = self.board.placement().filter(|_| cfg.enabled) else {
            return Vec::new();
        };
        let mut copies_by_key: HashMap<&str, usize> = HashMap::new();
        for unit in &placement.units {
            *copies_by_key.entry(unit.key.as_str()).or_insert(0) += 1;
        }
        let rows: HashMap<String, capture::Row> = self
            .board
            .rows()
            .into_iter()
            .map(|row| (row.key.clone(), row))
            .collect();
        placement
            .units
            .iter()
            .filter_map(|unit| {
                let row = rows.get(&unit.key)?;
                let copies = copies_by_key.get(unit.key.as_str()).copied().unwrap_or(1);
                let mut picture = view::head(row, cfg, base * cfg.scale, copies, painter)?;
                picture.background =
                    config::Rgba::or(&cfg.background, config::Rgba::rgb(16, 20, 24));
                picture.opacity = (cfg.opacity * 255.0).round() as u8;
                Some((unit.clone(), picture))
            })
            .collect()
    }
}

/// The top-left coordinate placing a widget of `size` at `fraction` of `from..to`, kept inside.
fn span(from: i32, to: i32, fraction: f32, size: i32) -> i32 {
    from + (((to - from) as f32 * fraction).round() as i32)
        .min(to - from - size)
        .max(0)
}

/// The fraction of `from..to` that `span` turns into `at`, for a widget of `size` kept inside.
fn fraction(at: i32, from: i32, to: i32, size: i32) -> f32 {
    let length = to - from;
    if length <= 0 {
        return 0.0;
    }
    (at - from).clamp(0, (length - size).max(0)) as f32 / length as f32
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
    fn a_dragged_position_maps_back_to_the_same_place() {
        let (from, to, size) = (100, 1100, 200);
        for at in [100, 101, 350, 899, 900] {
            assert_eq!(span(from, to, fraction(at, from, to, size), size), at);
        }
        // Dragged past either edge, the widget stays inside.
        assert_eq!(span(from, to, fraction(40, from, to, size), size), 100);
        assert_eq!(span(from, to, fraction(1000, from, to, size), size), 900);
    }

    fn drag_update(drag: &mut Drag, config: &Config, line: &str) -> (u64, Config) {
        let Some(Ok(Command::Update(update))) = options::command(line) else {
            panic!("expected a live form update");
        };
        (
            update.revision,
            update.apply(config, Some((drag.id, &mut drag.baseline))),
        )
    }

    #[test]
    fn releasing_at_the_press_position_after_a_reset_reports_the_move_back() {
        let id = WidgetId::Meter;
        let mut config = Config::parse(r#"{"widgets":{"meter":{"x":0.4,"y":0.3}}}"#).unwrap();
        let mut drag = Drag {
            id,
            offset: (0, 0),
            baseline: (0.4, 0.3),
        };
        let common = config.common_mut(id);
        (common.x, common.y) = (0.6, 0.5);

        let (revision, mut config) = drag_update(
            &mut drag,
            &config,
            r#"update {"revision":2,"config":{"widgets":{"meter":{"x":0.01}}}}"#,
        );
        assert_eq!(
            config::layout_message(id, revision, drag.changes(&config)).as_deref(),
            Some(r#"layout {"layout":{"meter":{"y":0.5}},"revision":2}"#)
        );

        let common = config.common_mut(id);
        common.x = fraction(400, 0, 1000, 100);
        common.y = fraction(300, 0, 1000, 100);
        assert_eq!(
            config::layout_message(id, revision, drag.changes(&config)).as_deref(),
            Some(r#"layout {"layout":{"meter":{"x":0.4}},"revision":2}"#)
        );
    }

    #[test]
    fn scale_and_other_widget_edits_do_not_absorb_an_unsaved_drag() {
        let id = WidgetId::Meter;
        let config = Config::parse(r#"{"widgets":{"meter":{"x":0.6,"y":0.5}}}"#).unwrap();
        let mut drag = Drag {
            id,
            offset: (0, 0),
            baseline: (0.4, 0.3),
        };
        let (revision, config) = drag_update(
            &mut drag,
            &config,
            r#"update {"revision":3,"config":{"widgets":{"meter":{"scale":2},"status":{"y":0.2}}}}"#,
        );
        assert_eq!(
            config::layout_message(id, revision, drag.changes(&config)).as_deref(),
            Some(r#"layout {"layout":{"meter":{"x":0.6,"y":0.5}},"revision":3}"#)
        );
    }
}
