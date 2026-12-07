//! User settings, stored as JSON in the app config directory and passed to the overlay as
//! command-line options.
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

pub const FILE_NAME: &str = "settings.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Panel size multiplier on top of the game-height based scale.
    pub scale: f32,
    /// Panel top-left corner as fractions of the game client area.
    pub anchor_x: f32,
    pub anchor_y: f32,
    /// Capture directory for the collector; empty keeps the collector default.
    pub output_dir: String,
    pub allow_uac: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            scale: 1.0,
            anchor_x: 0.01,
            anchor_y: 0.2,
            output_dir: String::new(),
            allow_uac: false,
        }
    }
}

impl Settings {
    /// Applies the overlay's own option limits so a saved file always launches.
    pub fn validate(&self) -> Result<(), String> {
        if !(0.25..=4.0).contains(&self.scale) {
            return Err("Scale must be between 0.25 and 4.".into());
        }
        if !(0.0..=1.0).contains(&self.anchor_x) || !(0.0..=1.0).contains(&self.anchor_y) {
            return Err("Panel position must be between 0 and 1.".into());
        }
        // Relative paths depend on the working directory, and the collector refuses values
        // that look like options, such as `--captures`.
        if self.output_dir().is_some_and(|dir| !dir.is_absolute()) {
            return Err("The capture directory must be an absolute path.".into());
        }
        Ok(())
    }

    /// Overlay options. `output_dir` is the capture directory as the overlay process sees it,
    /// which differs from `self.output_dir` under Wine.
    pub fn overlay_args(&self, output_dir: Option<OsString>) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "--scale".into(),
            self.scale.to_string().into(),
            "--anchor".into(),
            format!("{},{}", self.anchor_x, self.anchor_y).into(),
        ];
        if let Some(dir) = output_dir {
            args.extend(["--output-dir".into(), dir]);
        }
        if self.allow_uac {
            args.push("--allow-uac".into());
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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    fs::write(
        &temporary,
        serde_json::to_vec_pretty(settings).map_err(io::Error::other)?,
    )?;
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
            output_dir: "/tmp/captures".into(),
            allow_uac: true,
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
    }

    #[test]
    fn overlay_args_carry_every_setting() {
        let settings = Settings {
            scale: 1.5,
            anchor_x: 0.25,
            anchor_y: 0.5,
            output_dir: "ignored".into(),
            allow_uac: true,
        };
        let args = settings.overlay_args(Some(r"Z:\tmp\captures".into()));
        let expected = [
            "--scale",
            "1.5",
            "--anchor",
            "0.25,0.5",
            "--output-dir",
            r"Z:\tmp\captures",
            "--allow-uac",
        ];
        assert_eq!(args, expected.map(OsString::from));
        assert_eq!(Settings::default().overlay_args(None).len(), 4);
    }
}
