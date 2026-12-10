//! User settings, stored as JSON in the app config directory and passed to the overlay as
//! command-line options; the GUI also shows itself in the chosen language.
use crate::error::Error;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

pub const FILE_NAME: &str = "settings.json";
/// The longest time a battle's damage stays after it ends that the Settings page offers.
const MAX_KEEP_SECONDS: u32 = 600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Panel size multiplier on top of the game-height based scale.
    pub scale: f32,
    /// Panel top-left corner as fractions of the game client area.
    pub anchor_x: f32,
    pub anchor_y: f32,
    /// Seconds a battle's damage stays on the panel after the battle ends; 0 keeps it until the
    /// next battle starts.
    pub keep_seconds: u32,
    /// Capture directory for the collector; empty keeps the collector default.
    pub output_dir: String,
    pub language: Language,
    /// Downloads the operator name table when the GUI starts.
    pub auto_update_operators: bool,
    /// Another source of the operator name table, tried after GitHub and jsDelivr; empty for none.
    pub operators_url: String,
}

/// Language of the GUI and the overlay. `System` follows the system language: the GUI detects it
/// and starts the overlay in what it shows; an overlay started without `--lang` detects its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    SimplifiedChinese,
}

impl Language {
    /// The overlay's `--lang` and `lang` command code; `None` for `System`.
    pub fn code(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::English => Some("en"),
            Self::SimplifiedChinese => Some("zh-CN"),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            scale: 1.0,
            anchor_x: 0.01,
            anchor_y: 0.2,
            keep_seconds: 0,
            output_dir: String::new(),
            language: Language::System,
            auto_update_operators: true,
            operators_url: String::new(),
        }
    }
}

impl Settings {
    /// Applies the overlay's own option limits so a saved file always launches; the time a
    /// battle's damage stays is limited to what the Settings page offers.
    pub fn validate(&self) -> Result<(), Error> {
        if !(0.25..=4.0).contains(&self.scale) {
            return Err(Error::ScaleRange);
        }
        if !(0.0..=1.0).contains(&self.anchor_x) || !(0.0..=1.0).contains(&self.anchor_y) {
            return Err(Error::AnchorRange);
        }
        if self.keep_seconds > MAX_KEEP_SECONDS {
            return Err(Error::KeepRange);
        }
        // Relative paths depend on the working directory, and the collector refuses values
        // that look like options, such as `--captures`.
        if self.output_dir().is_some_and(|dir| !dir.is_absolute()) {
            return Err(Error::RelativeCaptureDir);
        }
        // The GUI's content security policy lets it download only over HTTPS.
        let url = self.operators_url.trim();
        if !url.is_empty() && !url.starts_with("https://") {
            return Err(Error::OperatorsUrl);
        }
        Ok(())
    }

    /// Overlay options. `output_dir` is the capture directory and `operators` the name table, as
    /// the overlay process sees them, which differs from local paths under Wine. The collector
    /// always gets `--allow-uac`: it asks for UAC only when Windows denies the read handle to the
    /// verified client, and pressing Start is the user's opt-in to that one prompt.
    pub fn overlay_args(
        &self,
        output_dir: Option<OsString>,
        operators: Option<OsString>,
    ) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "--scale".into(),
            self.scale.to_string().into(),
            "--anchor".into(),
            format!("{},{}", self.anchor_x, self.anchor_y).into(),
            "--keep".into(),
            self.keep_seconds.to_string().into(),
        ];
        if let Some(dir) = output_dir {
            args.extend(["--output-dir".into(), dir]);
        }
        args.push("--allow-uac".into());
        if let Some(lang) = self.language.code() {
            args.extend(["--lang".into(), lang.into()]);
        }
        if let Some(operators) = operators {
            args.extend(["--operators".into(), operators]);
        }
        args
    }

    /// The configured capture directory, if any.
    pub fn output_dir(&self) -> Option<PathBuf> {
        let dir = self.output_dir.trim();
        (!dir.is_empty()).then(|| PathBuf::from(dir))
    }
}

/// A missing file yields the defaults; fields missing from the file take their defaults.
pub fn load(path: &Path) -> io::Result<Settings> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(error),
    }
}

/// Writes through a temporary file so a crash never leaves a truncated settings file.
pub fn save(path: &Path, settings: &Settings) -> io::Result<()> {
    write(
        path,
        &serde_json::to_vec_pretty(settings).map_err(io::Error::other)?,
    )
}

/// Replaces `path` with `bytes` through a temporary file next to it, so a crash never leaves a
/// truncated file; creates the directory if needed.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("adc-gui-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_file_and_missing_fields_fall_back_to_defaults() {
        let dir = scratch("defaults");
        assert_eq!(load(&dir.join(FILE_NAME)).unwrap(), Settings::default());

        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE_NAME), br#"{"scale":2.0,"unknown":1}"#).unwrap();
        let loaded = load(&dir.join(FILE_NAME)).unwrap();
        assert_eq!(
            loaded,
            Settings {
                scale: 2.0,
                ..Settings::default()
            }
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saved_settings_load_back_unchanged() {
        let dir = scratch("roundtrip");
        let path = dir.join("nested").join(FILE_NAME);
        let settings = Settings {
            scale: 1.5,
            anchor_x: 0.5,
            anchor_y: 0.75,
            keep_seconds: 30,
            output_dir: "/tmp/captures".into(),
            language: Language::SimplifiedChinese,
            auto_update_operators: false,
            operators_url: "https://mirror.example/battle_data.json".into(),
        };
        save(&path, &settings).unwrap();
        assert_eq!(load(&path).unwrap(), settings);
        assert!(!path.with_extension("json.tmp").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_values_the_overlay_would_refuse() {
        assert!(
            Settings {
                scale: 0.2,
                ..Settings::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Settings {
                anchor_y: 1.5,
                ..Settings::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Settings {
                keep_seconds: MAX_KEEP_SECONDS + 1,
                ..Settings::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Settings {
                output_dir: "--captures".into(),
                ..Settings::default()
            }
            .validate()
            .is_err()
        );
        assert!(Settings::default().validate().is_ok());
        assert!(
            Settings {
                output_dir: std::env::temp_dir().to_string_lossy().into_owned(),
                ..Settings::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            Settings {
                operators_url: "http://mirror.example/battle_data.json".into(),
                ..Settings::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn overlay_args_carry_every_setting() {
        let settings = Settings {
            scale: 1.5,
            anchor_x: 0.25,
            anchor_y: 0.5,
            keep_seconds: 45,
            output_dir: "ignored".into(),
            language: Language::SimplifiedChinese,
            auto_update_operators: true,
            operators_url: String::new(),
        };
        let args = settings.overlay_args(
            Some(r"Z:\tmp\captures".into()),
            Some(r"Z:\tmp\operators.json".into()),
        );
        let expected = [
            "--scale",
            "1.5",
            "--anchor",
            "0.25,0.5",
            "--keep",
            "45",
            "--output-dir",
            r"Z:\tmp\captures",
            "--allow-uac",
            "--lang",
            "zh-CN",
            "--operators",
            r"Z:\tmp\operators.json",
        ];
        assert_eq!(args, expected.map(OsString::from));
        // Without a language, the overlay gets no `--lang` and detects the system language.
        assert_eq!(Settings::default().overlay_args(None, None).len(), 7);
    }
}
