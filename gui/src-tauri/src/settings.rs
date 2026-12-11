//! User settings in the app config directory. Widget configuration is opaque to the launcher;
//! only positions reported by the overlay are merged here.
use crate::error::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

pub const FILE_NAME: &str = "settings.json";
pub type OverlayConfig = Map<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub overlay: OverlayConfig,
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

/// The widgets with a place of their own, and the fields a move or scale in the game changes.
const PLACED: [&str; 3] = ["meter", "status", "curve"];
const COORDINATES: [&str; 3] = ["x", "y", "scale"];

fn coordinate<'a>(overlay: &'a OverlayConfig, id: &str, key: &str) -> Option<&'a Value> {
    overlay.get("widgets")?.get(id)?.get(key)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            overlay: Map::new(),
            output_dir: String::new(),
            language: Language::System,
            auto_update_operators: true,
            operators_url: String::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), Error> {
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
        let mut args = Vec::new();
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

    /// For a save: a coordinate the form left as it read it (`base`, by widget) keeps the value
    /// in `disk`, which a move in the game may have written since.
    pub fn keep_layout(&mut self, base: &OverlayConfig, disk: &Settings) {
        for id in PLACED {
            for key in COORDINATES {
                let Some(current) = coordinate(&disk.overlay, id, key) else {
                    continue;
                };
                if coordinate(&self.overlay, id, key) == base.get(id).and_then(|at| at.get(key)) {
                    object(object(&mut self.overlay, "widgets"), id)
                        .insert(key.into(), current.clone());
                }
            }
        }
    }

    /// Merge only coordinates of positioned widgets and return exactly those fields for the GUI.
    pub fn merge_layout(&mut self, mut layout: OverlayConfig) -> OverlayConfig {
        layout.retain(|id, position| {
            if !PLACED.contains(&id.as_str()) {
                return false;
            }
            let Some(coords) = position.as_object_mut() else {
                return false;
            };
            coords.retain(|key, value| COORDINATES.contains(&key.as_str()) && value.is_number());
            if coords.is_empty() {
                return false;
            }
            let widget = object(object(&mut self.overlay, "widgets"), id);
            for (key, value) in coords.iter() {
                widget.insert(key.clone(), value.clone());
            }
            true
        });
        layout
    }

    /// The configured capture directory, if any.
    pub fn output_dir(&self) -> Option<PathBuf> {
        let dir = self.output_dir.trim();
        (!dir.is_empty()).then(|| PathBuf::from(dir))
    }
}

fn object<'a>(parent: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let entry = parent.entry(key).or_insert(Value::Null);
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("entry is an object")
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
        fs::write(dir.join(FILE_NAME), br#"{"scale":2.0,"anchorX":0.8,"anchorY":0.5,"keepSeconds":30,"unknown":1,"language":"en"}"#).unwrap();
        let loaded = load(&dir.join(FILE_NAME)).unwrap();
        assert_eq!(
            loaded,
            Settings {
                language: Language::English,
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
            overlay: serde_json::from_str(r#"{"keepSeconds":30,"widgets":{"meter":{"x":0.2}}}"#)
                .unwrap(),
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
    fn rejects_non_object_overlay_configuration() {
        for json in [
            r#"{"overlay":null}"#,
            r#"{"overlay":[]}"#,
            r#"{"overlay":1}"#,
        ] {
            assert!(serde_json::from_str::<Settings>(json).is_err());
        }
    }

    #[test]
    fn rejects_relative_capture_paths_and_insecure_name_table_urls() {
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
    fn overlay_args_carry_only_launch_options() {
        let settings = Settings {
            output_dir: "ignored".into(),
            language: Language::SimplifiedChinese,
            ..Settings::default()
        };
        let args = settings.overlay_args(
            Some(r"Z:\tmp\captures".into()),
            Some(r"Z:\tmp\operators.json".into()),
        );
        let expected = [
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
        assert_eq!(
            Settings::default().overlay_args(None, None),
            [OsString::from("--allow-uac")]
        );
    }

    #[test]
    fn layout_updates_only_coordinates_of_the_widgets_that_moved() {
        let mut settings = Settings {
            overlay: serde_json::from_str(r##"{"keepSeconds":75,"widgets":{"meter":{"x":0.1,"barColor":"#445566"},"status":{"scale":2}}}"##).unwrap(),
            ..Settings::default()
        };
        let layout = serde_json::from_str(r#"{"meter":{"x":0.7,"y":0.3,"scale":1.5,"enabled":false},"curve":{"x":0.2,"scale":"large"},"heads":{"x":0.9}}"#).unwrap();
        assert_eq!(
            Value::Object(settings.merge_layout(layout)),
            serde_json::json!({"meter":{"x":0.7,"y":0.3,"scale":1.5}, "curve":{"x":0.2}})
        );
        assert_eq!(
            Value::Object(settings.overlay),
            serde_json::json!({
                "keepSeconds":75, "widgets":{
                    "meter":{"x":0.7,"y":0.3,"scale":1.5,"barColor":"#445566"},
                    "status":{"scale":2}, "curve":{"x":0.2}
                }
            })
        );
    }

    #[test]
    fn a_save_keeps_coordinates_moved_since_the_form_read_them() {
        let settings = |overlay: &str| Settings {
            overlay: serde_json::from_str(overlay).unwrap(),
            ..Settings::default()
        };
        // The form read x 0.1 and scale 1; since then the widget was dragged to 0.7 and
        // scaled to 1.5 in the game, and the user set scale 2 and another option in the form.
        let disk = settings(
            r#"{"widgets":{"meter":{"x":0.7,"scale":1.5,"maxRows":8},"curve":{"y":0.4}}}"#,
        );
        let base =
            serde_json::from_str(r#"{"meter":{"x":0.1,"scale":1},"curve":{"y":0.4}}"#).unwrap();
        let mut sent =
            settings(r#"{"widgets":{"meter":{"x":0.1,"scale":2,"maxRows":5},"curve":{"y":0.4}}}"#);
        sent.keep_layout(&base, &disk);
        assert_eq!(
            Value::Object(sent.overlay),
            serde_json::json!({"widgets":{"meter":{"x":0.7,"scale":2,"maxRows":5},"curve":{"y":0.4}}})
        );
    }
}
