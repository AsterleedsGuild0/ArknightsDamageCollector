use crate::text::Lang;
use std::{ffi::OsString, path::PathBuf, time::Duration};

pub const USAGE: &str = "Usage: arknights-damage-overlay [--collector <exe>] [--output-dir <directory>] [--allow-uac]\n\
    [--scale <factor>] [--anchor <x>,<y>] [--keep <seconds>] [--lang <en|zh-CN>] [--operators <file>]\n\n\
    Starts arknights-damage-collector (default: next to this program) and shows per-operator\n\
    damage over the game window. On Windows, use the tray icon to hide the panel or exit; the\n\
    overlay also exits a few seconds after the game closes. Under Wine/Proton there is no tray,\n\
    and the overlay exits if the game window does not appear within a minute. On Windows the\n\
    panel shows while the game window is on screen and not minimized, behind windows in front of\n\
    the game; under Wine/Proton only while the game is active, once the pointer is over it. The\n\
    panel clears when a battle starts.\n\n\
    --output-dir: capture directory passed to the collector\n\
    (default: %LOCALAPPDATA%\\ArknightsDamageCollector\\captures).\n\
    --allow-uac: allows the collector to ask once for UAC if Windows denies its read handle.\n\
    The overlay starts the collector in the background without terminal I/O, so it will not\n\
    ask unless this option is passed. The GUI passes it automatically.\n\
    --scale: size multiplier on top of the game-height based scale (0.25 to 4).\n\
    --anchor: panel top-left corner as fractions of the game client area (default 0.01,0.2).\n\
    --keep: seconds a battle's damage stays on the panel after the battle ends (0 to 3600;\n\
    default 0 keeps it until the next battle starts).\n\
    --lang: language of the panel, tray menu and messages (default: the Windows display\n\
    language if it is Simplified Chinese, else English).\n\
    --operators: operator names, a copy of MAA's battle_data.json. Without it, or if it cannot\n\
    be read, operators.json next to this program; without that, operators show their codenames.\n\n\
    Standard input takes commands, one per line: `lang <en|zh-CN>` switches the language.";

#[derive(Debug)]
pub struct Options {
    pub collector: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub allow_uac: bool,
    pub scale: f32,
    pub anchor: (f32, f32),
    /// How long a battle's damage stays after the battle ends; `None` until the next one starts.
    pub keep: Option<Duration>,
    /// `None` follows the Windows display language.
    pub lang: Option<Lang>,
    /// `None` reads `operators.json` next to this program, if it exists.
    pub operators: Option<PathBuf>,
}

/// Returns `Ok(None)` for `--help`.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Option<Options>, String> {
    let mut options = Options {
        collector: None,
        output: None,
        allow_uac: false,
        scale: 1.0,
        anchor: (0.01, 0.2),
        keep: None,
        lang: None,
        operators: None,
    };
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
            Some("--collector") => options.collector = Some(value()?.into()),
            Some("--output-dir") => options.output = Some(value()?.into()),
            Some("--operators") => options.operators = Some(value()?.into()),
            Some("--scale") => {
                options.scale = value()?
                    .to_str()
                    .and_then(|text| text.parse().ok())
                    .filter(|scale| (0.25..=4.0).contains(scale))
                    .ok_or("--scale takes a number from 0.25 to 4")?
            }
            Some("--anchor") => {
                options.anchor = value()?
                    .to_str()
                    .and_then(anchor)
                    .ok_or("--anchor takes <x>,<y> fractions from 0 to 1")?
            }
            Some("--keep") => {
                let seconds = value()?
                    .to_str()
                    .and_then(|text| text.parse::<u64>().ok())
                    .filter(|seconds| *seconds <= 3600)
                    .ok_or("--keep takes whole seconds from 0 to 3600")?;
                options.keep = (seconds > 0).then(|| Duration::from_secs(seconds));
            }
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
    Ok(Some(options))
}

fn anchor(text: &str) -> Option<(f32, f32)> {
    let (x, y) = text.split_once(',')?;
    let unit = |part: &str| part.trim().parse().ok().filter(|v| (0.0..=1.0).contains(v));
    Some((unit(x)?, unit(y)?))
}

/// The language a standard input line switches to: `lang <en|zh-CN>`. Other lines are ignored.
pub fn lang_command(line: &str) -> Option<Lang> {
    match line.trim().split_once(' ')? {
        ("lang", code) => Lang::from_code(code.trim()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_language_commands_and_ignores_other_lines() {
        assert_eq!(lang_command("lang zh-CN\n"), Some(Lang::SimplifiedChinese));
        assert_eq!(lang_command("lang en"), Some(Lang::English));
        assert_eq!(lang_command("lang fr"), None);
        assert_eq!(lang_command("lang"), None);
        assert_eq!(lang_command("scale 2"), None);
        assert_eq!(lang_command(""), None);
    }

    #[test]
    fn keep_zero_lasts_until_the_next_battle() {
        let keep = |value: &str| {
            parse(["--keep", value].map(OsString::from)).map(|options| options.unwrap().keep)
        };
        assert_eq!(keep("30"), Ok(Some(Duration::from_secs(30))));
        assert_eq!(keep("0"), Ok(None));
        assert!(keep("3601").is_err());
        assert!(keep("2.5").is_err());
    }
}
