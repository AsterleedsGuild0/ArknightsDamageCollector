use crate::{
    config::{Config, Update},
    text::Lang,
};
use std::{ffi::OsString, path::PathBuf};

pub const USAGE: &str = "Usage: arknights-damage-overlay [--collector <exe>] [--collector-mode <auto|readonly|enhanced>]\n\
    [--output-dir <directory>] [--allow-uac] [--config <file>] [--lang <en|zh-CN>] [--operators <file>] [--live]\n\n\
    Starts arknights-damage-collector (default: next to this program) and shows per-operator\n\
    damage in widgets over the game window. On Windows, use the tray icon to hide the widgets or\n\
    exit; the overlay also exits a few seconds after the game closes. Under Wine/Proton there is\n\
    no tray, and the overlay exits if the game window does not appear within a minute. On Windows,\n\
    widgets show while the game is on screen and not minimized, behind normal windows in front of\n\
    it. Under Wine/Proton, outside edit mode they show only while the game is active and first\n\
    appear when the pointer is over it. Totals stay until your next battle or the configured\n\
    timeout. Spectating does not replace them.\n\n\
    --output-dir: archive directory used only when recording is enabled\n\
    (default: %LOCALAPPDATA%\\ArknightsDamageCollector\\captures).\n\
    --allow-uac: allows the collector to ask once for UAC if Windows denies its read handle.\n\
    The overlay starts the collector in the background without terminal I/O, so it will not\n\
    ask unless this option is passed. The GUI passes it automatically.\n\
    --config: path to a JSON file containing the GUI's `overlay` object; missing fields use defaults.\n\
     `sampleHz` sets statistics sampling (default 20), `cameraHz` sets camera sampling (default\n\
     60), and `refreshHz` sets widget refresh (default 25). All three are independent and range\n\
     from 1 to 100 Hz. `recordCaptures` also saves JSONL to disk when true\n\
    (default false). The live stream works without any capture files.\n\
    --lang: language of the widgets, tray menu and messages (default: the Windows display\n\
    language if it is Simplified Chinese, else English).\n\
    --operators: operator names, a copy of MAA's battle_data.json. Without it, or if it cannot\n\
    be read, operators.json next to this program; without that, operators show their codenames.\n\
    --live: emit `live <json>` snapshots on stdout for the GUI; closing stdin stops the overlay.\n\
    --initial-update: read the GUI's first `update` from stdin before starting the collector.\n\n\
    Standard input takes commands, one per line: `lang <en|zh-CN>` switches the language,\n\
    `config <json>` replaces the configuration, `pause` / `resume` freeze or resume the display,\n\
    `show-game` brings the game window forward, and `edit on` or `edit off` switches edit mode,\n\
    in which every enabled widget shows, moves with the mouse and scales with the wheel. The\n\
    GUI uses `update {\"revision\":n,\"config\":{...}}` to preserve omitted placed coordinates.\n\
    Move and scale reports on standard output are `layout {\"revision\":n,\"layout\":{\"<widget>\":{...}}}`.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollectorMode {
    Auto,
    #[default]
    Readonly,
    Enhanced,
}

impl CollectorMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "readonly" => Some(Self::Readonly),
            "enhanced" => Some(Self::Enhanced),
            _ => None,
        }
    }
}

/// Primary collector to launch and optional built-in read-only fallback executable.
#[derive(Debug, PartialEq, Eq)]
pub struct CollectorPlan {
    pub primary: PathBuf,
    pub fallback: Option<PathBuf>,
}

pub fn resolve_collector_plan(
    overlay_exe: &std::path::Path,
    explicit: Option<&std::path::Path>,
    mode: CollectorMode,
) -> CollectorPlan {
    let builtin = overlay_exe.with_file_name(crate::protocol::COLLECTOR_EXE);
    let sibling_enhanced = overlay_exe.with_file_name(crate::protocol::ENHANCED_COLLECTOR_EXE);
    match mode {
        CollectorMode::Readonly => CollectorPlan {
            primary: builtin,
            fallback: None,
        },
        CollectorMode::Enhanced => CollectorPlan {
            primary: explicit.map(PathBuf::from).unwrap_or(sibling_enhanced),
            fallback: None,
        },
        CollectorMode::Auto => {
            let primary = match explicit {
                Some(path) => path.to_path_buf(),
                None if sibling_enhanced.is_file() => sibling_enhanced,
                None => builtin.clone(),
            };
            let fallback = (primary != builtin && builtin.is_file()).then_some(builtin);
            CollectorPlan { primary, fallback }
        }
    }
}

#[derive(Debug)]
pub struct Options {
    pub collector: Option<PathBuf>,
    pub collector_mode: CollectorMode,
    pub output: Option<PathBuf>,
    pub allow_uac: bool,
    /// Standalone configuration file.
    pub config: Option<PathBuf>,
    /// `None` follows the Windows display language.
    pub lang: Option<Lang>,
    /// `None` reads `operators.json` next to this program, if it exists.
    pub operators: Option<PathBuf>,
    /// Emit `live <json>` presentation snapshots on stdout for the GUI.
    pub live: bool,
    pub initial_update: bool,
    /// Receive collector snapshots/state from a host-managed external process (e.g. native Linux
    /// ELF hook collector) over `feed-*` stdin commands instead of spawning a Win32 child first.
    pub external_feed: bool,
    /// Path to an `ADC3` file-backed 60 Hz camera link shared with a native Linux collector.
    pub camera_file: Option<PathBuf>,
}

/// Returns `Ok(None)` for `--help`.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Option<Options>, String> {
    let mut options = Options {
        collector: None,
        collector_mode: CollectorMode::Readonly,
        output: None,
        allow_uac: false,
        config: None,
        lang: None,
        operators: None,
        live: false,
        initial_update: false,
        external_feed: false,
        camera_file: None,
    };
    let mut mode_explicit = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{} requires a value", arg.to_string_lossy()))
        };
        match arg.to_str() {
            Some("--help" | "-h") => return Ok(None),
            Some("--allow-uac") => options.allow_uac = true,
            Some("--live") => options.live = true,
            Some("--initial-update") => options.initial_update = true,
            Some("--external-feed") => options.external_feed = true,
            Some("--camera-file") => options.camera_file = Some(value()?.into()),
            Some("--collector") => options.collector = Some(value()?.into()),
            Some("--collector-mode") => {
                mode_explicit = true;
                options.collector_mode = value()?
                    .to_str()
                    .and_then(CollectorMode::parse)
                    .ok_or("--collector-mode takes auto, readonly, or enhanced")?;
            }
            Some("--output-dir") => options.output = Some(value()?.into()),
            Some("--config") => options.config = Some(value()?.into()),
            Some("--operators") => options.operators = Some(value()?.into()),
            Some("--lang") => {
                options.lang = Some(
                    value()?
                        .to_str()
                        .and_then(Lang::from_code)
                        .ok_or("--lang takes en or zh-CN")?,
                )
            }
            _ => return Err(format!("unknown option {}", arg.to_string_lossy())),
        }
    }
    // Preserve standalone `--collector <exe>` compatibility when `--collector-mode` is omitted:
    // keep built-in read-only by default, but run an explicit custom collector with fallback.
    if !mode_explicit && options.collector.is_some() {
        options.collector_mode = CollectorMode::Auto;
    }
    Ok(Some(options))
}

/// Read exactly one command. Leave any following commands buffered for the UI reader.
pub fn initial_update(
    mut input: impl std::io::BufRead,
    base: &Config,
) -> Result<(Config, u64), String> {
    let mut line = String::new();
    input.read_line(&mut line).map_err(|e| e.to_string())?;
    let Some(Command::Update(update)) = command(&line).transpose()? else {
        return Err("expected initial update".into());
    };
    let revision = update.revision;
    Ok((update.apply(base, None), revision))
}

/// A command on standard input; the GUI sends them while the overlay runs.
#[derive(Debug, PartialEq)]
pub enum Command {
    Lang(Lang),
    Config(Box<Config>),
    Update(Box<Update>),
    Edit(bool),
    Pause,
    Resume,
    ShowGame,
    /// External host-managed collector JSONL snapshot line (`--external-feed`).
    FeedEntry(String),
    /// External host-managed collector stderr / `adc-state` line (`--external-feed`).
    FeedState(String),
    /// External collector exited with a fallback code (10/11); switch to Wine `.exe` fallback.
    FeedFallback(Option<i32>),
    /// External collector exited cleanly or fatally (no fallback).
    FeedExit(Option<i32>),
    /// Graceful stop request while stdin remains open for final external feed frames and exit code.
    Stop,
    /// The launcher's command pipe closed; standalone stdin EOF is not a stop request.
    Quit,
}

/// The command a standard input line holds: `None` for lines that are not commands, an error for
/// a configuration that does not parse.
pub fn command(line: &str) -> Option<Result<Command, String>> {
    let trimmed = line.trim();
    match trimmed {
        "pause" => return Some(Ok(Command::Pause)),
        "resume" => return Some(Ok(Command::Resume)),
        "show-game" => return Some(Ok(Command::ShowGame)),
        "stop" => return Some(Ok(Command::Stop)),
        _ => {}
    }
    let (name, argument) = trimmed.split_once(' ')?;
    let argument = argument.trim();
    match name {
        "lang" => Lang::from_code(argument).map(|lang| Ok(Command::Lang(lang))),
        "config" => Some(Config::parse(argument).map(|config| Command::Config(Box::new(config)))),
        "update" => Some(Update::parse(argument).map(|update| Command::Update(Box::new(update)))),
        "edit" => match argument {
            "on" => Some(Ok(Command::Edit(true))),
            "off" => Some(Ok(Command::Edit(false))),
            _ => None,
        },
        "feed-entry" if !argument.is_empty() => Some(Ok(Command::FeedEntry(argument.to_owned()))),
        "feed-state" if !argument.is_empty() => Some(Ok(Command::FeedState(argument.to_owned()))),
        "feed-fallback" => {
            let code = if argument == "none" {
                None
            } else {
                Some(argument.parse::<i32>().ok()?)
            };
            Some(Ok(Command::FeedFallback(code)))
        }
        "feed-exit" => {
            let code = if argument == "none" {
                None
            } else {
                Some(argument.parse::<i32>().ok()?)
            };
            Some(Ok(Command::FeedExit(code)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_commands_and_ignores_other_lines() {
        let lang = |line| match command(line) {
            Some(Ok(Command::Lang(lang))) => Some(lang),
            _ => None,
        };
        assert_eq!(lang("lang zh-CN\n"), Some(Lang::SimplifiedChinese));
        assert_eq!(lang("lang en"), Some(Lang::English));
        assert!(command("lang fr").is_none());
        assert!(command("lang").is_none());
        assert!(command("scale 2").is_none());
        assert!(command("").is_none());
        assert_eq!(command("edit on\r\n"), Some(Ok(Command::Edit(true))));
        assert_eq!(command("edit off"), Some(Ok(Command::Edit(false))));
        assert!(command("edit maybe").is_none());
        assert_eq!(command("pause\n"), Some(Ok(Command::Pause)));
        assert_eq!(command("resume\r\n"), Some(Ok(Command::Resume)));
        assert_eq!(command("show-game"), Some(Ok(Command::ShowGame)));
        let parsed = parse([OsString::from("--live")]).unwrap().unwrap();
        assert!(parsed.live);
        assert!(!parsed.initial_update);
        assert!(!parsed.external_feed);
        assert!(parsed.camera_file.is_none());

        let ext = parse(
            [
                "--live",
                "--external-feed",
                "--camera-file",
                r"Z:\tmp\adc-cam.bin",
            ]
            .map(OsString::from),
        )
        .unwrap()
        .unwrap();
        assert!(ext.external_feed);
        assert_eq!(ext.camera_file, Some(PathBuf::from(r"Z:\tmp\adc-cam.bin")));
        assert_eq!(
            command("feed-entry {\"version\":5}\n"),
            Some(Ok(Command::FeedEntry("{\"version\":5}".into())))
        );
        assert_eq!(
            command("feed-state Waiting for the official Windows client."),
            Some(Ok(Command::FeedState(
                "Waiting for the official Windows client.".into()
            )))
        );
        assert_eq!(
            command("feed-fallback 11"),
            Some(Ok(Command::FeedFallback(Some(11))))
        );
        assert_eq!(
            command("feed-fallback none"),
            Some(Ok(Command::FeedFallback(None)))
        );
        assert_eq!(command("feed-exit 0"), Some(Ok(Command::FeedExit(Some(0)))));
        assert_eq!(command("stop"), Some(Ok(Command::Stop)));
    }

    #[test]
    fn gui_start_uses_saved_recording_and_rate_before_later_commands() {
        let mut input = &b"update {\"revision\":7,\"config\":{\"recordCaptures\":true,\"sampleHz\":12}}\npause\n"[..];
        let (config, revision) = initial_update(&mut input, &Config::default()).unwrap();
        assert!(config.record_captures);
        assert_eq!((config.sample_hz, revision), (12, 7));
        assert_eq!(input, b"pause\n");
        for invalid in ["", "pause\n", "update {\n"] {
            assert!(initial_update(invalid.as_bytes(), &Config::default()).is_err());
        }
    }

    #[test]
    fn a_config_command_carries_the_whole_configuration() {
        let Some(Ok(Command::Config(config))) =
            command(r#"config {"keepSeconds":5,"widgets":{"status":{"enabled":false}}}"#)
        else {
            panic!("not a configuration");
        };
        assert_eq!(config.keep_seconds, 5);
        assert!(!config.widgets.status.common.enabled);
        assert!(config.widgets.meter.common.enabled);
        assert!(matches!(command("config {"), Some(Err(_))));
    }

    #[test]
    fn collector_mode_parsing_and_plan_resolution() {
        let default_parsed = parse(std::iter::empty::<OsString>()).unwrap().unwrap();
        assert_eq!(default_parsed.collector_mode, CollectorMode::Readonly);

        let explicit_collector = parse([
            OsString::from("--collector"),
            OsString::from("custom.exe"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(explicit_collector.collector_mode, CollectorMode::Auto);

        let parsed = parse([
            OsString::from("--collector-mode"),
            OsString::from("readonly"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(parsed.collector_mode, CollectorMode::Readonly);
        assert!(
            parse([
                OsString::from("--collector-mode"),
                OsString::from("invalid"),
            ])
            .is_err()
        );

        let dir = std::env::temp_dir().join(format!("adc-overlay-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let overlay = dir.join("arknights-damage-overlay.exe");
        let builtin = dir.join(crate::protocol::COLLECTOR_EXE);
        let enhanced = dir.join(crate::protocol::ENHANCED_COLLECTOR_EXE);
        std::fs::write(&builtin, b"open").unwrap();

        // Auto without sibling enhanced -> built-in only, no fallback.
        let plan = resolve_collector_plan(&overlay, None, CollectorMode::Auto);
        assert_eq!(plan.primary, builtin);
        assert_eq!(plan.fallback, None);

        // Auto with sibling enhanced -> enhanced primary + built-in fallback.
        std::fs::write(&enhanced, b"closed").unwrap();
        let plan = resolve_collector_plan(&overlay, None, CollectorMode::Auto);
        assert_eq!(plan.primary, enhanced);
        assert_eq!(plan.fallback, Some(builtin.clone()));

        // Readonly ignores sibling enhanced and custom collector.
        let plan = resolve_collector_plan(&overlay, Some(&enhanced), CollectorMode::Readonly);
        assert_eq!(plan.primary, builtin);
        assert_eq!(plan.fallback, None);

        // Enhanced never sets a fallback.
        let plan = resolve_collector_plan(&overlay, None, CollectorMode::Enhanced);
        assert_eq!(plan.primary, enhanced);
        assert_eq!(plan.fallback, None);

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
