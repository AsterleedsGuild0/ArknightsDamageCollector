//! User settings in the app config directory. Widget configuration is opaque to the launcher;
//! only positions reported by the overlay are merged here.
use crate::error::Error;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
#[cfg(any(not(target_os = "macos"), test))]
use std::ffi::OsString;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub const FILE_NAME: &str = "settings.json";
pub type OverlayConfig = Map<String, Value>;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestoreScope {
    Positions,
    Overlay,
}

/// Strategy for selecting between the bundled read-only collector and an optional enhanced
/// external collector (`arknights-instance-collector.exe`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollectorMode {
    /// Prefer a configured `collectorPath` or sibling `arknights-instance-collector` / `.exe`,
    /// automatically falling back to the bundled read-only collector on exit codes 10/11.
    Auto,
    /// Always use the bundled read-only collector (default for fresh installs and legacy
    /// configs without an explicit `collectorPath`).
    #[default]
    Readonly,
    /// Require the enhanced/external collector without automatic fallback.
    Enhanced,
}

impl CollectorMode {
    pub fn cli_value(self) -> Option<&'static str> {
        match self {
            Self::Auto => Some("auto"),
            Self::Readonly => None,
            Self::Enhanced => Some("enhanced"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub overlay: OverlayConfig,
    /// Capture directory for the collector; empty keeps the collector default.
    pub output_dir: String,
    /// Strategy for choosing between built-in read-only and optional enhanced collectors.
    pub collector_mode: CollectorMode,
    /// Optional path to an external JSONL collector executable; empty auto-discovers a sibling
    /// enhanced collector in `auto`/`enhanced` mode or uses the bundled read-only collector.
    pub collector_path: String,
    pub language: Language,
    /// Downloads the operator name table when the GUI starts.
    pub auto_update_operators: bool,
    /// Another source of the operator name table, tried after GitHub and jsDelivr; empty for none.
    pub operators_url: String,
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct RawSettings {
            overlay: OverlayConfig,
            output_dir: String,
            collector_mode: Option<CollectorMode>,
            collector_path: String,
            language: Language,
            auto_update_operators: bool,
            operators_url: String,
        }

        impl Default for RawSettings {
            fn default() -> Self {
                let defaults = Settings::default();
                Self {
                    overlay: defaults.overlay,
                    output_dir: defaults.output_dir,
                    collector_mode: None,
                    collector_path: defaults.collector_path,
                    language: defaults.language,
                    auto_update_operators: defaults.auto_update_operators,
                    operators_url: defaults.operators_url,
                }
            }
        }

        let raw = RawSettings::deserialize(deserializer)?;
        let collector_mode = match raw.collector_mode {
            Some(mode) => mode,
            // Legacy configs written before `collectorMode` existed: preserve an explicit
            // external `collectorPath`, but stay on built-in read-only when no path was set
            // so upgrading never silently launches a sibling executable.
            None if !raw.collector_path.trim().is_empty() => CollectorMode::Auto,
            None => CollectorMode::Readonly,
        };
        Ok(Self {
            overlay: raw.overlay,
            output_dir: raw.output_dir,
            collector_mode,
            collector_path: raw.collector_path,
            language: raw.language,
            auto_update_operators: raw.auto_update_operators,
            operators_url: raw.operators_url,
        })
    }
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
const COORDINATES: [&str; 5] = ["x", "y", "scale", "dock", "dockY"];

fn coordinate_range(key: &str) -> Option<(f64, f64)> {
    match key {
        "x" | "y" => Some((0.0, 1.0)),
        "scale" => Some((0.25, 4.0)),
        _ => None,
    }
}

fn valid_coordinate(key: &str, value: &Value) -> bool {
    let Some(number) = value.as_f64() else {
        return false;
    };
    match key {
        "dock" => matches!(number, 0.0 | 1.0 | 2.0 | 3.0),
        "dockY" => number == -1.0 || (0.0..=1.0).contains(&number),
        _ => coordinate_range(key).is_some_and(|(min, max)| (min..=max).contains(&number)),
    }
}

#[derive(Deserialize)]
pub struct LayoutReport {
    revision: u64,
    layout: OverlayConfig,
}

#[derive(Serialize)]
pub struct LayoutResult {
    sequence: u64,
    layout: OverlayConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}

/// Only form saves cross the two pipes. The overlay echoes the last revision it applied;
/// older reports may still update any fields that a newer form save did not touch.
#[derive(Default)]
pub struct LayoutOrder {
    revision: u64,
    // Form revisions cannot order drags made after that form was applied.
    sequence: u64,
    reset: Option<Reset>,
    started: u64,
    saved: [[u64; COORDINATES.len()]; PLACED.len()],
}

struct Reset {
    id: u64,
    before: OverlayConfig,
    written: OverlayConfig,
}

impl LayoutOrder {
    // Order errors as well as receipts across IPC channels. Only an actual
    // commit may invalidate Undo or change the persisted layout.
    pub fn next_sequence(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    /// Once a newer layout wins, dragging back to defaults cannot revive Undo.
    pub fn committed(&mut self, overlay: &OverlayConfig) -> u64 {
        if self.reset.as_ref().is_some_and(|r| &r.written != overlay) {
            self.reset = None;
        }
        self.next_sequence()
    }

    /// The caller holds the same lock as record_layout from load through commit.
    /// Undo must compare against disk, even if the GUI has not seen the last drag.
    pub fn save_form(
        &mut self,
        path: &Path,
        settings: &mut Settings,
        base: &OverlayConfig,
        restore: Option<RestoreScope>,
        undo: Option<u64>,
    ) -> Result<(OverlayConfig, u64, u64, OverlayConfig), Error> {
        let disk = load(path).map_err(|e| Error::read_settings(path, e))?;
        let before = (matches!(restore, Some(RestoreScope::Overlay)) && undo.is_none())
            .then(|| disk.overlay.clone());
        let (update, edits) = if let Some(id) = undo {
            let reset = self
                .reset
                .as_ref()
                .filter(|reset| {
                    matches!(restore, Some(RestoreScope::Overlay))
                        && reset.id == id
                        && disk.overlay == reset.written
                })
                .ok_or(Error::OverlayChanged)?;
            // Restore the exact (possibly sparse) file. Stamp every position
            // from the reset so a delayed report cannot reintroduce its values.
            *settings = disk;
            let mut live = settings.clone();
            let mut edits = live.take_layout(&OverlayConfig::new());
            settings.overlay = reset.before.clone();
            live.overlay = settings.overlay.clone();
            live.clamp_restored_layout();
            let previous = live.take_layout(&OverlayConfig::new());
            for (id, fields) in previous {
                if let Value::Object(fields) = fields {
                    object(&mut edits, &id).extend(fields);
                }
            }
            live.merge_layout(edits.clone());
            (live.overlay, edits)
        } else {
            settings.prepare_save(base, disk, restore)
        };
        save(path, settings).map_err(|e| Error::write_settings(path, e))?;
        let revision = self.form_saved(&edits);
        let sequence = self.committed(&settings.overlay);
        if let Some(before) = before {
            self.reset = Some(Reset {
                id: sequence,
                before,
                written: settings.overlay.clone(),
            });
        } else if undo.is_some() {
            self.reset = None;
        }
        Ok((update, revision, sequence, edits))
    }

    /// A report names only the fields it tried to persist, even on failure.
    /// A read error must never lead to writing defaults over an existing file.
    pub fn save_layout(&mut self, path: &Path, report: LayoutReport) -> Option<LayoutResult> {
        let layout = self.accept(report);
        if layout.is_empty() {
            return None;
        }
        let (mut settings, read_error) = match load(path) {
            Ok(settings) => (settings, None),
            Err(error) => (Settings::default(), Some(Error::read_settings(path, error))),
        };
        let layout = settings.merge_layout(layout);
        if layout.is_empty() {
            return None;
        }
        let error = read_error.or_else(|| {
            save(path, &settings)
                .err()
                .map(|error| Error::write_settings(path, error))
        });
        let sequence = if error.is_some() {
            self.next_sequence()
        } else {
            self.committed(&settings.overlay)
        };
        Some(LayoutResult {
            sequence,
            layout,
            error,
        })
    }

    pub fn start(&mut self) -> u64 {
        self.revision += 1;
        self.started = self.revision;
        self.started
    }

    pub fn form_saved(&mut self, layout: &OverlayConfig) -> u64 {
        if !layout.is_empty() {
            self.revision += 1;
            for (id, stamps) in PLACED.into_iter().zip(&mut self.saved) {
                if let Some(fields) = layout.get(id) {
                    for (key, stamp) in COORDINATES.into_iter().zip(stamps) {
                        if fields.get(key).is_some() {
                            *stamp = self.revision;
                        }
                    }
                }
            }
        }
        self.revision
    }

    pub fn accept(&self, report: LayoutReport) -> OverlayConfig {
        if report.revision < self.started || report.revision > self.revision {
            return OverlayConfig::new();
        }
        let LayoutReport {
            revision,
            mut layout,
        } = report;
        for (id, stamps) in PLACED.into_iter().zip(self.saved) {
            if let Some(fields) = layout.get_mut(id).and_then(Value::as_object_mut) {
                for (key, stamp) in COORDINATES.into_iter().zip(stamps) {
                    if stamp > revision {
                        fields.remove(key);
                    }
                }
            }
        }
        layout
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            overlay: Map::new(),
            output_dir: String::new(),
            collector_mode: CollectorMode::Readonly,
            collector_path: String::new(),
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
        // macOS and Readonly mode neither show nor use this field, so a relative or cross-OS
        // path left in settings must not block saving or starting read-only collection.
        if !cfg!(target_os = "macos")
            && self.collector_mode != CollectorMode::Readonly
            && self
                .collector_path()
                .is_some_and(|path| !path.is_absolute())
        {
            return Err(Error::RelativeCollectorPath);
        }
        // The GUI's content security policy lets it download only over HTTPS.
        let url = self.operators_url.trim();
        if !url.is_empty() && !url.starts_with("https://") {
            return Err(Error::OperatorsUrl);
        }
        Ok(())
    }

    /// Overlay options. `collector`, `output_dir`, and `operators` are paths as the overlay
    /// process sees them, which differs from local paths under Wine. The collector always gets
    /// `--allow-uac`: it asks for UAC only when Windows denies the read handle to the verified
    /// client, and pressing Start is the user's opt-in to that one prompt.
    #[cfg(any(not(target_os = "macos"), test))]
    pub fn overlay_args(
        &self,
        collector: Option<OsString>,
        output_dir: Option<OsString>,
        operators: Option<OsString>,
    ) -> Vec<OsString> {
        let mut args = Vec::new();
        if let Some(collector) = collector {
            args.extend(["--collector".into(), collector]);
        }
        if let Some(mode) = self.collector_mode.cli_value() {
            args.extend(["--collector-mode".into(), mode.into()]);
        }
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

    /// Prepare the saved file and the live config. Only the latter omits unchanged layout.
    pub fn prepare_save(
        &mut self,
        base: &OverlayConfig,
        mut disk: Self,
        restore: Option<RestoreScope>,
    ) -> (OverlayConfig, OverlayConfig) {
        let mut edits = self.take_layout(base);
        // The form displays clamped coordinates. Retain the original numbers on disk
        // unless the user changes them, without sending them to the live overlay.
        let current = disk.take_layout_where(|_, key, value| {
            (coordinate_range(key).is_some() && value.is_number()) || valid_coordinate(key, value)
        });
        // A reset touches only its own fields. Preserve disk-only widget options on
        // a position reset and keep other tabs intact on both kinds of reset.
        if let Some(scope) = restore {
            match scope {
                RestoreScope::Positions => {
                    for fields in edits.values_mut().filter_map(Value::as_object_mut) {
                        fields.remove("scale");
                    }
                }
                RestoreScope::Overlay => disk.overlay = std::mem::take(&mut self.overlay),
            }
            *self = disk;
        }
        self.merge_layout(edits.clone());
        let update = self.overlay.clone();
        for (id, fields) in current {
            if let Value::Object(fields) = fields {
                let widget = object(object(&mut self.overlay, "widgets"), &id);
                for (key, value) in fields {
                    widget.entry(key).or_insert(value);
                }
            }
        }
        (update, edits)
    }

    /// Match fillOverlay for hand-edited numbers on the live copy only.
    /// Reports remain strict, and invalid dock modes and anchors use the reset defaults.
    fn clamp_restored_layout(&mut self) {
        let Some(widgets) = self.overlay.get_mut("widgets") else {
            return;
        };
        for id in PLACED {
            for key in COORDINATES {
                if let Some((min, max)) = coordinate_range(key)
                    && let Some(value) = widgets.get_mut(id).and_then(|w| w.get_mut(key))
                    && let Some(n) = value.as_f64()
                    && !(min..=max).contains(&n)
                {
                    *value = Value::from(n.clamp(min, max));
                }
            }
        }
    }

    /// Remove placed coordinates, returning only valid changes to send to the overlay.
    fn take_layout(&mut self, base: &OverlayConfig) -> OverlayConfig {
        self.take_layout_where(|id, key, value| {
            valid_coordinate(key, value) && Some(value) != base.get(id).and_then(|w| w.get(key))
        })
    }

    fn take_layout_where(&mut self, keep: impl Fn(&str, &str, &Value) -> bool) -> OverlayConfig {
        let mut layout = OverlayConfig::new();
        if let Some(widgets) = self
            .overlay
            .get_mut("widgets")
            .and_then(Value::as_object_mut)
        {
            for id in PLACED {
                if let Some(widget) = widgets.get_mut(id).and_then(Value::as_object_mut) {
                    let mut edits = Map::new();
                    for key in COORDINATES {
                        if let Some(value) = widget.remove(key)
                            && keep(id, key, &value)
                        {
                            edits.insert(key.into(), value);
                        }
                    }
                    if !edits.is_empty() {
                        layout.insert(id.into(), Value::Object(edits));
                    }
                }
            }
        }
        layout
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
            coords.retain(|key, value| valid_coordinate(key, value));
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

    /// The configured external collector executable, if any.
    pub fn collector_path(&self) -> Option<PathBuf> {
        let path = self.collector_path.trim();
        (!path.is_empty()).then(|| PathBuf::from(path))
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
    fn a_layout_write_failure_names_only_the_unsaved_fields_in_delivery_order() {
        let dir = scratch("layout-failure");
        let path = dir.join(FILE_NAME);
        let mut order = LayoutOrder::default();
        let revision = order.start();
        let report = |fields: &str| LayoutReport {
            revision,
            layout: serde_json::from_str(fields).unwrap(),
        };
        let scale = |n| report(&format!(r#"{{"meter":{{"scale":{n}}}}}"#));
        let saved = order.save_layout(&path, scale(1.2)).unwrap();
        assert!(saved.error.is_none());
        // Block the atomic write without changing permissions or the saved file.
        let temporary = dir.join(format!("{FILE_NAME}.tmp"));
        fs::create_dir(&temporary).unwrap();
        let failed = order.save_layout(&path, scale(1.3)).unwrap();
        let wire = serde_json::to_value(&failed).unwrap();
        assert_eq!(wire["error"]["kind"], "writeSettings");
        assert_eq!(wire["layout"], serde_json::json!({"meter":{"scale":1.3}}));
        fs::remove_dir(&temporary).unwrap();
        let dock = order
            .save_layout(&path, report(r#"{"meter":{"dock":2,"dockY":0.4}}"#))
            .unwrap();
        assert!(dock.error.is_none());
        assert!(dock.layout["meter"].get("scale").is_none());
        let meter = &load(&path).unwrap().overlay["widgets"]["meter"];
        assert_eq!(meter["scale"], 1.2);
        assert_eq!(meter["dock"], 2);
        let retry = order.save_layout(&path, scale(1.3)).unwrap();
        assert!(retry.error.is_none());
        assert!(
            saved.sequence < failed.sequence
                && failed.sequence < dock.sequence
                && dock.sequence < retry.sequence
        );
        assert_eq!(
            load(&path).unwrap().overlay["widgets"]["meter"]["scale"],
            1.3
        );
        fs::write(&path, b"bad json").unwrap();
        let unreadable = order.save_layout(&path, scale(1.4)).unwrap();
        assert!(matches!(unreadable.error, Some(Error::ReadSettings { .. })));
        assert_eq!(fs::read(&path).unwrap(), b"bad json");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_checks_persisted_drag_even_at_the_reset_revision() {
        let dir = scratch("undo-after-drag");
        let path = dir.join(FILE_NAME);
        let mut order = LayoutOrder::default();
        let mut disk = Settings::default();
        disk.merge_layout(serde_json::from_str(r#"{"meter":{"dock":1}}"#).unwrap());
        save(&path, &disk).unwrap();
        let mut form = Settings::default();
        form.merge_layout(serde_json::from_str(r#"{"meter":{"dock":0,"dockY":-1}}"#).unwrap());
        let scope = Some(RestoreScope::Overlay);
        let (_, revision, id, _) = order
            .save_form(&path, &mut form, &OverlayConfig::new(), scope, None)
            .unwrap();
        let report = LayoutReport {
            revision,
            layout: serde_json::from_str(r#"{"meter":{"dock":2,"dockY":0.4}}"#).unwrap(),
        };
        let mut newer = load(&path).unwrap();
        newer.merge_layout(order.accept(report));
        save(&path, &newer).unwrap();
        assert!(matches!(
            order.save_form(&path, &mut form, &OverlayConfig::new(), scope, Some(id)),
            Err(Error::OverlayChanged)
        ));
        assert_eq!(load(&path).unwrap(), newer);

        // Once committed, the intervening drag expires the token even if
        // a second drag later returns to exactly the reset coordinates.
        order.committed(&newer.overlay);
        save(&path, &form).unwrap();
        order.committed(&form.overlay);
        assert!(matches!(
            order.save_form(&path, &mut form, &OverlayConfig::new(), scope, Some(id)),
            Err(Error::OverlayChanged)
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_clamps_hand_edited_coordinates_only_for_the_running_overlay() {
        let path = scratch("undo-ranges").join(FILE_NAME);
        let disk = Settings {
            overlay: serde_json::from_str(
                r#"{"widgets":{
                "meter":{"scale":0.1,"x":-3,"y":1.5,"dockY":1.2},
                "curve":{"scale":9,"dock":5},
                "status":{"scale":"invalid"}
            }}"#,
            )
            .unwrap(),
            ..Settings::default()
        };
        save(&path, &disk).unwrap();
        let mut form = Settings::default();
        form.merge_layout(
            serde_json::from_str(
                r#"{
            "meter":{"x":0.01,"y":0.2,"scale":1,"dockY":-1},
            "curve":{"scale":1,"dock":0},
            "status":{"scale":1}
        }"#,
            )
            .unwrap(),
        );
        let mut order = LayoutOrder::default();
        let scope = Some(RestoreScope::Overlay);
        let empty = OverlayConfig::new();
        let (_, _, id, _) = order
            .save_form(&path, &mut form, &empty, scope, None)
            .unwrap();
        let (update, _, _, _) = order
            .save_form(&path, &mut form, &empty, scope, Some(id))
            .unwrap();
        assert_eq!(load(&path).unwrap(), disk);
        assert_eq!(form, disk);
        let widgets = &update["widgets"];
        assert_eq!(widgets["meter"]["scale"], 0.25);
        assert_eq!(widgets["meter"]["x"], 0.0);
        assert_eq!(widgets["meter"]["y"], 1.0);
        assert_eq!(widgets["meter"]["dockY"], -1);
        assert_eq!(widgets["curve"]["scale"], 4.0);
        assert_eq!(widgets["curve"]["dock"], 0);
        assert_eq!(widgets["status"]["scale"], 1);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_failed_undo_write_leaves_the_reset_available_for_one_retry() {
        let dir = scratch("undo-write-failure");
        let path = dir.join(FILE_NAME);
        let disk = Settings {
            overlay: serde_json::from_str(
                r#"{"keepSeconds":175,"widgets":{"meter":{"dock":1,"scale":1.8}}}"#,
            )
            .unwrap(),
            ..Settings::default()
        };
        save(&path, &disk).unwrap();
        let mut order = LayoutOrder::default();
        let empty = OverlayConfig::new();
        let scope = Some(RestoreScope::Overlay);
        let mut form = Settings::default();
        let (_, _, id, _) = order
            .save_form(&path, &mut form, &empty, scope, None)
            .unwrap();
        let reset = load(&path).unwrap();
        assert_ne!(reset.overlay, disk.overlay);

        let temporary = dir.join(format!("{FILE_NAME}.tmp"));
        fs::create_dir(&temporary).unwrap();
        let mut undo = || order.save_form(&path, &mut reset.clone(), &empty, scope, Some(id));
        assert!(matches!(undo(), Err(Error::WriteSettings { .. })));
        assert_eq!(load(&path).unwrap(), reset);
        fs::remove_dir(&temporary).unwrap();
        undo().unwrap();
        assert_eq!(load(&path).unwrap().overlay, disk.overlay);
        assert!(matches!(undo(), Err(Error::OverlayChanged)));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_restores_the_exact_pre_reset_overlay_once_and_keeps_other_settings() {
        let dir = scratch("undo-snapshot");
        let path = dir.join(FILE_NAME);
        let mut order = LayoutOrder::default();
        let disk = Settings {
            overlay: serde_json::from_str(
                r#"{"widgets":{"meter":{"dock":2,"custom":"untouched"}}}"#,
            )
            .unwrap(),
            ..Settings::default()
        };
        save(&path, &disk).unwrap();
        let mut form = Settings::default();
        form.merge_layout(
            serde_json::from_str(r#"{"meter":{"dock":0,"dockY":-1,"scale":1}}"#).unwrap(),
        );
        let scope = Some(RestoreScope::Overlay);
        let empty = OverlayConfig::new();
        let (_, rev, id, _) = order
            .save_form(&path, &mut form, &empty, scope, None)
            .unwrap();
        form.language = Language::English;
        save(&path, &form).unwrap();
        let (update, _, _, _) = order
            .save_form(&path, &mut form, &empty, scope, Some(id))
            .unwrap();
        assert_eq!(load(&path).unwrap().overlay, disk.overlay);
        assert_eq!(form.language, Language::English);
        assert_eq!(update["widgets"]["meter"]["dock"], 2);
        assert_eq!(update["widgets"]["meter"]["scale"], 1);
        let late = LayoutReport {
            revision: rev,
            layout: serde_json::from_str(r#"{"meter":{"scale":2}}"#).unwrap(),
        };
        assert!(order.accept(late)["meter"].as_object().unwrap().is_empty());
        assert!(matches!(
            order.save_form(&path, &mut form, &empty, scope, Some(id)),
            Err(Error::OverlayChanged)
        ));
        fs::remove_dir_all(dir).unwrap();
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
            collector_mode: CollectorMode::Enhanced,
            collector_path: "/tmp/custom-collector.exe".into(),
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
        let relative = Settings {
            collector_mode: CollectorMode::Auto,
            collector_path: "--collector".into(),
            ..Settings::default()
        }
        .validate();
        if cfg!(target_os = "macos") {
            assert!(relative.is_ok());
        } else {
            assert!(matches!(relative, Err(Error::RelativeCollectorPath)));
        }
        // Readonly hides and ignores `collector_path`, so an invalid hidden value must not block.
        assert!(
            Settings {
                collector_mode: CollectorMode::Readonly,
                collector_path: "--collector".into(),
                ..Settings::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            Settings {
                collector_mode: CollectorMode::Auto,
                collector_path: std::env::temp_dir()
                    .join("custom-collector.exe")
                    .to_string_lossy()
                    .into_owned(),
                ..Settings::default()
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn legacy_settings_without_collector_mode_stay_readonly_unless_path_is_explicit() {
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.collector_mode, CollectorMode::Readonly);
        assert!(empty.collector_path.is_empty());

        let blank_path: Settings = serde_json::from_str(r#"{"collectorPath":"   "}"#).unwrap();
        assert_eq!(blank_path.collector_mode, CollectorMode::Readonly);

        let custom_path: Settings =
            serde_json::from_str(r#"{"collectorPath":"C:\\tools\\custom.exe"}"#).unwrap();
        assert_eq!(custom_path.collector_mode, CollectorMode::Auto);
        assert_eq!(custom_path.collector_path, r"C:\tools\custom.exe");

        let explicit_auto: Settings = serde_json::from_str(r#"{"collectorMode":"auto"}"#).unwrap();
        assert_eq!(explicit_auto.collector_mode, CollectorMode::Auto);

        // Preserve the pre-existing operators_url validation check in the previous test below.
    }

    #[test]
    fn rejects_non_https_operators_url() {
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
            Some(r"Z:\tmp\custom-collector.exe".into()),
            Some(r"Z:\tmp\captures".into()),
            Some(r"Z:\tmp\operators.json".into()),
        );
        let expected = [
            "--collector",
            r"Z:\tmp\custom-collector.exe",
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
            Settings::default().overlay_args(None, None, None),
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
    fn invalid_drag_fields_never_replace_a_saved_position() {
        let mut settings = Settings::default();
        let initial = serde_json::from_str(r#"{"meter":{"x":0.5,"y":0.25,"scale":1.25}}"#).unwrap();
        settings.merge_layout(initial);
        let bad =
            serde_json::from_str(r#"{"meter":{"x":-1,"y":1.5,"scale":0,"dock":2,"dockY":0.0}}"#)
                .unwrap();
        assert_eq!(
            Value::Object(settings.merge_layout(bad)),
            serde_json::json!({"meter":{"dock":2,"dockY":0.0}})
        );
        assert_eq!(
            settings.overlay["widgets"]["meter"],
            serde_json::json!({"x":0.5,"y":0.25,"scale":1.25,"dock":2,"dockY":0.0})
        );
    }

    #[test]
    fn saving_a_form_does_not_send_or_reset_unedited_layout() {
        let settings = |overlay: &str| Settings {
            overlay: serde_json::from_str(overlay).unwrap(),
            ..Settings::default()
        };
        let disk = settings(r#"{"widgets":{"meter":{"x":0.7,"scale":1.5}}}"#);
        let base = serde_json::from_str(r#"{"meter":{"x":0.1,"y":0.2,"scale":1}}"#).unwrap();
        let mut form = settings(r#"{"widgets":{"meter":{"x":0.1,"y":0.2,"scale":2,"maxRows":5}}}"#);
        let (update, edits) = form.prepare_save(&base, disk, None);
        assert_eq!(
            Value::Object(update),
            serde_json::json!({"widgets":{"meter":{"scale":2,"maxRows":5}}})
        );
        assert_eq!(
            Value::Object(edits),
            serde_json::json!({"meter":{"scale":2}})
        );
        assert_eq!(
            Value::Object(form.overlay),
            serde_json::json!({"widgets":{"meter":{"x":0.7,"scale":2,"maxRows":5}}})
        );
    }

    #[test]
    fn unedited_hand_set_coordinates_survive_saves_and_position_reset() {
        let dir = scratch("preserve-ranges");
        let path = dir.join(FILE_NAME);
        let mut order = LayoutOrder::default();
        let disk = Settings {
            overlay: serde_json::from_str(
                r#"{"widgets":{"meter":{"scale":0.1,"x":1.2,"y":-0.1}}}"#,
            )
            .unwrap(),
            ..Settings::default()
        };
        save(&path, &disk).unwrap();
        let mut form = Settings {
            language: Language::English,
            ..Settings::default()
        };
        let base: OverlayConfig =
            serde_json::from_str(r#"{"meter":{"scale":0.25,"x":1,"y":0}}"#).unwrap();
        form.merge_layout(base.clone());
        let (update, _, _, edits) = order
            .save_form(&path, &mut form, &base, None, None)
            .unwrap();
        assert!(edits.is_empty());
        assert_eq!(update["widgets"]["meter"], serde_json::json!({}));
        assert_eq!(load(&path).unwrap().overlay, disk.overlay);

        form.merge_layout(
            serde_json::from_str(r#"{"meter":{"scale":0.25,"x":0.01,"y":0.2}}"#).unwrap(),
        );
        let scale = serde_json::from_str(r#"{"meter":{"scale":0.25}}"#).unwrap();
        let (update, _, _, _) = order
            .save_form(
                &path,
                &mut form,
                &scale,
                Some(RestoreScope::Positions),
                None,
            )
            .unwrap();
        assert_eq!(
            update["widgets"]["meter"],
            serde_json::json!({"x":0.01,"y":0.2})
        );
        assert_eq!(
            load(&path).unwrap().overlay["widgets"]["meter"],
            serde_json::json!({"scale":0.1,"x":0.01,"y":0.2})
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn position_reset_keeps_a_concurrent_scale_but_full_reset_replaces_it() {
        let mut order = LayoutOrder::default();
        let before = order.start();
        let layout = |text| serde_json::from_str::<OverlayConfig>(text).unwrap();
        let mut disk = Settings::default();
        disk.merge_layout(layout(
            r#"{"meter":{"x":0.4,"scale":2,"dock":2,"dockY":0.5}}"#,
        ));
        let mut form = Settings::default();
        form.merge_layout(layout(
            r#"{"meter":{"x":0.01,"y":0.2,"scale":1.5,"dock":0,"dockY":-1}}"#,
        ));
        disk.output_dir = "/latest".to_owned();
        disk.overlay["widgets"]["meter"]["customStyle"] = Value::from("preserve");
        let (live, edits) = form.prepare_save(
            &layout(r#"{"meter":{"scale":1.5}}"#),
            disk,
            Some(RestoreScope::Positions),
        );
        assert_eq!(form.output_dir, "/latest");
        assert_eq!(form.overlay["widgets"]["meter"]["customStyle"], "preserve");
        let reset = order.form_saved(&edits);
        assert_eq!(form.overlay["widgets"]["meter"]["scale"], 2);
        assert_eq!(
            live["widgets"]["meter"],
            serde_json::json!({"x":0.01,"y":0.2,"dock":0,"dockY":-1,"customStyle":"preserve"})
        );
        let late = |revision| LayoutReport {
            revision,
            layout: layout(r#"{"meter":{"x":0.8,"scale":2.5,"dock":1,"dockY":0.9}}"#),
        };
        assert_eq!(
            order.accept(late(before))["meter"],
            serde_json::json!({"scale":2.5})
        );

        let mut defaults = form.clone();
        defaults.merge_layout(layout(r#"{"meter":{"scale":1}}"#));
        defaults.output_dir.clear();
        let (live, edits) =
            defaults.prepare_save(&OverlayConfig::new(), form, Some(RestoreScope::Overlay));
        assert_eq!(defaults.output_dir, "/latest");
        order.form_saved(&edits);
        assert_eq!(live["widgets"]["meter"]["scale"], 1);
        assert!(
            order.accept(late(reset))["meter"]
                .as_object()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn docking_survives_a_stale_form_and_does_not_erase_the_inside_position() {
        let dir = scratch("docking");
        let path = dir.join(FILE_NAME);
        let mut order = LayoutOrder::default();
        let revision = order.start();
        let layout = |text| serde_json::from_str::<OverlayConfig>(text).unwrap();
        let base = layout(r#"{"meter":{"x":0.25,"y":0.2,"dock":0,"dockY":-1}}"#);
        let mut form = Settings::default();
        form.merge_layout(base.clone());
        let mut disk = form.clone();
        let drag = layout(
            r#"{"meter":{"dock":2.0,"dockY":0.4},"heads":{"dock":1},"curve":{"dock":4,"dockY":2}}"#,
        );
        let merged = disk.merge_layout(order.accept(LayoutReport {
            revision,
            layout: drag,
        }));
        assert_eq!(merged, layout(r#"{"meter":{"dock":2.0,"dockY":0.4}}"#));
        form.merge_layout(layout(r#"{"meter":{"scale":1.5}}"#));
        let (live, _) = form.prepare_save(&base, disk, None);
        assert_eq!(live, layout(r#"{"widgets":{"meter":{"scale":1.5}}}"#));
        save(&path, &form).unwrap();
        let mut restored = load(&path).unwrap();
        let persisted = &restored.overlay["widgets"]["meter"];
        assert_eq!(
            persisted,
            &serde_json::json!({"x":0.25,"y":0.2,"dock":2.0,"dockY":0.4,"scale":1.5})
        );
        let reset = layout(r#"{"meter":{"dock":0,"dockY":-1}}"#);
        order.form_saved(&reset);
        restored.merge_layout(reset);
        let late = order.accept(LayoutReport {
            revision,
            layout: layout(r#"{"meter":{"dock":1,"dockY":0.8,"scale":2}}"#),
        });
        assert_eq!(
            restored.merge_layout(late),
            layout(r#"{"meter":{"scale":2}}"#)
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn delayed_overlay_updates_keep_newer_form_edits_on_disk() {
        let dir = scratch("layout-order");
        let path = dir.join(FILE_NAME);
        let mut order = LayoutOrder::default();
        let initial = order.start();
        let mut settings = Settings::default();
        settings.merge_layout(serde_json::from_str(r#"{"meter":{"x":0.1,"scale":1}}"#).unwrap());
        save(&path, &settings).unwrap();

        let base = serde_json::from_str(r#"{"meter":{"x":0.1,"scale":1}}"#).unwrap();
        let mut form = settings;
        form.merge_layout(serde_json::from_str(r#"{"meter":{"scale":2}}"#).unwrap());
        let (_, edits) = form.prepare_save(&base, load(&path).unwrap(), None);
        save(&path, &form).unwrap();
        let saved = order.form_saved(&edits);

        let receive = |order: &LayoutOrder, revision, layout| {
            let report = serde_json::from_value(
                serde_json::json!({ "revision": revision, "layout": layout }),
            )
            .unwrap();
            let mut settings = load(&path).unwrap();
            let accepted = settings.merge_layout(order.accept(report));
            save(&path, &settings).unwrap();
            Value::Object(accepted)
        };
        let json = |text: &str| serde_json::from_str::<Value>(text).unwrap();
        assert_eq!(
            receive(&order, initial, json(r#"{"meter":{"x":0.7}}"#)),
            json(r#"{"meter":{"x":0.7}}"#)
        );
        assert_eq!(
            receive(&order, initial, json(r#"{"meter":{"scale":1.1}}"#)),
            json("{}")
        );
        assert_eq!(
            Value::Object(load(&path).unwrap().overlay),
            json(r#"{"widgets":{"meter":{"x":0.7,"scale":2}}}"#)
        );
        assert_eq!(
            receive(&order, saved, json(r#"{"meter":{"scale":2.2}}"#)),
            json(r#"{"meter":{"scale":2.2}}"#)
        );
        order.start();
        assert_eq!(
            receive(&order, saved, json(r#"{"meter":{"x":0.8}}"#)),
            json("{}")
        );
        assert_eq!(
            Value::Object(load(&path).unwrap().overlay),
            json(r#"{"widgets":{"meter":{"x":0.7,"scale":2.2}}}"#)
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
