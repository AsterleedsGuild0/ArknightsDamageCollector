//! Process lifetime, the message loop and the tray icon. Single-threaded apart from the reader of
//! language commands on stdin: the loop wakes on window messages or every `FRAME` milliseconds
//! to follow the game window.
use crate::{
    capture::{self, Board, Tail},
    collector::Collector,
    game::{self, Lookup},
    names,
    options::{self, Options},
    panel::{self, Line, Panel, View},
    text::{self, Lang},
    wide,
};
use std::{
    cell::Cell,
    env, io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SetLastError,
        WPARAM,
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
    panel::register().unwrap_or_else(|error| fail(&text::cannot_register_panel(error)));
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
    let board = Board::new(options.keep);
    let mut app = App {
        commands: commands(),
        options,
        wine,
        output,
        not_before,
        collector,
        tail: None,
        problem: None,
        board,
        game: None,
        scale: 0.0,
        rebuild: true,
        hidden: false,
        seen_game: false,
        missing_since: None,
        next_poll: now,
        next_lookup: now,
        quit: false,
    };
    app.run(controller);
}

/// Language commands from stdin (`options::lang_command`), read on their own thread so the loop
/// never blocks on them. The GUI sends one whenever its language changes.
fn commands() -> Receiver<Lang> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            if let Some(lang) = options::lang_command(&line)
                && sender.send(lang).is_err()
            {
                break;
            }
        }
    });
    receiver
}

struct App {
    commands: Receiver<Lang>,
    options: Options,
    wine: bool,
    output: PathBuf,
    not_before: u128,
    collector: Collector,
    tail: Option<Tail>,
    /// A capture read failure, shown instead of the collector status until reading recovers.
    problem: Option<String>,
    board: Board,
    game: Option<(HWND, Panel)>,
    scale: f32,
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
        while let Ok(lang) = self.commands.try_recv() {
            text::set_lang(lang);
            self.rebuild = true;
        }
        if now >= self.next_poll {
            self.next_poll = now + POLL;
            if self.collector.poll() {
                // Without the collector there is nothing to show; a launcher (the GUI) shows why
                // it ended and can start again.
                fail(self.collector.status());
            }
            if let Some(phase) = self.collector.phase() {
                self.board.follow(phase, now);
            }
            if self.tail.is_none() {
                self.problem =
                    match capture::find_capture(&self.output, self.collector.id(), self.not_before)
                    {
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
            self.rebuild = true;
        }
        if now >= self.next_lookup {
            self.next_lookup = now + LOOKUP;
            self.lookup(now);
        }
        self.place();
    }

    fn lookup(&mut self, now: Instant) {
        if self
            .game
            .as_ref()
            .is_some_and(|(hwnd, _)| game::is_alive(*hwnd))
        {
            return;
        }
        self.game = None;
        match game::find() {
            Lookup::One(hwnd) => {
                self.missing_since = None;
                let panel =
                    Panel::create().unwrap_or_else(|error| fail(&text::cannot_create_panel(error)));
                self.game = Some((hwnd, panel));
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
        let Some((hwnd, shown)) = self
            .game
            .as_ref()
            .map(|(hwnd, panel)| (*hwnd, panel.is_shown()))
        else {
            return;
        };
        // The panel is topmost. On Windows it shows while the game is on screen, active or not,
        // and leaves transparent the parts that windows in front of the game cover. Under Wine
        // it shows only while the game is active: xwayland-satellite attaches a newly mapped
        // popup to the X11 window the pointer last entered (else the last focused one), so the
        // panel is mapped only with the pointer on the game; once mapped it stays attached until
        // it is hidden again.
        let visible = if self.wine {
            game::is_foreground(hwnd)
        } else {
            game::is_on_screen(hwnd)
        };
        let client = (!self.hidden && visible)
            .then(|| game::client_rect(hwnd))
            .flatten()
            .filter(|client| shown || !self.wine || game::cursor_in(client));
        let view = client.and_then(|client| {
            let scale = ((client.bottom - client.top) as f32 / 1080.0).clamp(0.75, 3.0)
                * self.options.scale;
            (self.rebuild || scale != self.scale).then(|| {
                self.scale = scale;
                self.rebuild = false;
                self.view(scale)
            })
        });
        let Some((_, panel)) = &mut self.game else {
            return;
        };
        let Some(client) = client else {
            panel.hide();
            return;
        };
        let (width, height) = view.as_ref().map_or(panel.size(), panel::size);
        let span = |from: i32, to: i32, fraction: f32, size: i32| {
            from + ((((to - from) as f32) * fraction) as i32)
                .min(to - from - size)
                .max(0)
        };
        let x = span(client.left, client.right, self.options.anchor.0, width);
        let y = span(client.top, client.bottom, self.options.anchor.1, height);
        let covered = if self.wine {
            Some(Vec::new())
        } else {
            game::covering(
                hwnd,
                &RECT {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                },
            )
        };
        let Some(covered) = covered else {
            // The game window is going away: hide rather than show the panel uncovered, and
            // build the view again on the next frame.
            panel.hide();
            self.rebuild = true;
            return;
        };
        if let Err(error) = panel.show(view, x, y, &covered) {
            fail(&text::cannot_draw_panel(error));
        }
    }

    fn view(&self, scale: f32) -> View {
        View {
            title: self
                .board
                .seconds()
                .map_or_else(|| text::damage().into(), text::damage_after),
            status: self
                .problem
                .clone()
                .unwrap_or_else(|| text::collector_line(self.collector.status()).to_owned()),
            rows: self
                .board
                .rows()
                .into_iter()
                .map(|row| Line {
                    name: text::operator(&row.key).to_owned(),
                    total: grouped(row.total),
                    dps: row
                        .dps
                        .map_or_else(|| "-".into(), |dps| text::per_second(&grouped(dps))),
                    share: row.share,
                })
                .collect(),
            scale,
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

fn grouped(value: f64) -> String {
    let digits = format!("{:.0}", value.max(0.0));
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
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
