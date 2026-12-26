//! What the overlay shows and how: one JSON object, sent by the GUI as `config <json>` on standard
//! input or read from `--config <file>`. Every field is optional: a partial object is merged over
//! the defaults below, and numbers are clamped to what the overlay can draw. The GUI mirrors these
//! defaults (`gui/src/overlayConfig.ts`); change both together.
use crate::protocol::{DEFAULT_CAMERA_HZ, DEFAULT_SAMPLE_HZ, MAX_HZ, RECORD_OFF, RECORD_ON};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const DEFAULT_REFRESH_HZ: u32 = 25;

/// A widget, by its key in the configuration and in `layout` messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WidgetId {
    Meter,
    Status,
    Curve,
}

impl WidgetId {
    /// The widgets the user places; the operator labels follow the operators instead.
    pub const PLACED: [Self; 3] = [Self::Meter, Self::Status, Self::Curve];

    pub fn key(self) -> &'static str {
        match self {
            Self::Meter => "meter",
            Self::Status => "status",
            Self::Curve => "curve",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// `#RRGGBB` or `#RRGGBBAA`.
    pub fn parse(text: &str) -> Option<Self> {
        let hex = text.trim().strip_prefix('#')?;
        if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
        Some(Self {
            r: byte(0)?,
            g: byte(2)?,
            b: byte(4)?,
            a: if hex.len() == 8 { byte(6)? } else { 255 },
        })
    }

    /// `text` as a color, or `fallback` when it is not one.
    pub fn or(text: &str, fallback: Self) -> Self {
        Self::parse(text).unwrap_or(fallback)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStyle {
    /// A font face; empty for the language's default face.
    pub font: String,
    /// Pixels at scale 1, that is, on a 1080-pixel-high game.
    pub size: f32,
    pub bold: bool,
    pub color: String,
}

impl TextStyle {
    fn new(size: f32, bold: bool, color: &str) -> Self {
        Self {
            font: String::new(),
            size,
            bold,
            color: color.into(),
        }
    }

    fn clamp(&mut self) {
        self.size = self.size.clamp(8.0, 72.0);
    }
}

/// Numeric IDs are shared with the GUI and the macOS layout reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Value", into = "u8")]
#[repr(u8)]
pub enum Dock {
    Inside = 0,
    Left = 1,
    Right = 2,
    Auto = 3,
}

impl From<Dock> for u8 {
    fn from(value: Dock) -> Self {
        value as u8
    }
}

impl From<Value> for Dock {
    fn from(value: Value) -> Self {
        match value.as_f64() {
            Some(1.0) => Self::Left,
            Some(2.0) => Self::Right,
            Some(3.0) => Self::Auto,
            _ => Self::Inside,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    /// The last inside position, as fractions of the game client area.
    pub x: f32,
    pub y: f32,
    pub dock: Dock,
    /// Separate outside height. -1 follows the inside height until first dragged.
    pub dock_y: f32,
}

impl Position {
    pub fn inside(x: f32, y: f32) -> Self {
        Self {
            x,
            y,
            dock: Dock::Inside,
            dock_y: -1.0,
        }
    }
}

/// Settings every placed widget has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Common {
    pub enabled: bool,
    #[serde(flatten)]
    pub position: Position,
    /// Multiplied with the scale derived from the game height.
    pub scale: f32,
    pub opacity: f32,
    pub background: String,
}

impl Common {
    fn new(enabled: bool, x: f32, y: f32) -> Self {
        Self {
            enabled,
            position: Position::inside(x, y),
            scale: 1.0,
            opacity: 1.0,
            background: BACKGROUND.into(),
        }
    }

    fn clamp(&mut self) {
        let p = &mut self.position;
        p.x = finite(p.x, 0.0).clamp(0.0, 1.0);
        p.y = finite(p.y, 0.0).clamp(0.0, 1.0);
        if !(0.0..=1.0).contains(&p.dock_y) {
            p.dock_y = -1.0;
        }
        self.scale = finite(self.scale, 1.0).clamp(SCALE.0, SCALE.1);
        self.opacity = finite(self.opacity, 1.0).clamp(0.1, 1.0);
    }
}

pub const SCALE: (f32, f32) = (0.25, 4.0);
const BACKGROUND: &str = "#101418C8";
const ACCENT: &str = "#00E676";
const TEXT: &str = "#ECEEF0";
const DIM: &str = "#A0A6AC";

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// Which numbers a list shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Columns {
    pub damage: bool,
    pub dps: bool,
    pub hps: bool,
    pub share: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meter {
    #[serde(flatten)]
    pub common: Common,
    pub title: TextStyle,
    pub name: TextStyle,
    pub value: TextStyle,
    pub bar_color: String,
    pub columns: Columns,
    pub max_rows: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(flatten)]
    pub common: Common,
    pub text: TextStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Metric {
    /// Damage per second over the last few seconds.
    Dps,
    /// Healing per second over the last few seconds.
    Hps,
    /// Cumulative damage.
    Damage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Series {
    /// One line per contributing operator, in internal ID order.
    Operators,
    /// One line for all operators together.
    Total,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Curve {
    #[serde(flatten)]
    pub common: Common,
    pub title: TextStyle,
    pub axis: TextStyle,
    pub metric: Metric,
    #[serde(default)]
    pub dual_axis: bool,
    pub series: Series,
    /// Game seconds the plot spans.
    pub window_seconds: u32,
    /// The plot area in pixels at scale 1.
    pub width: u32,
    pub height: u32,
    pub swap_axes: bool,
    // DPS and cumulative damage retain the original flat JSON keys.
    #[serde(flatten)]
    pub dps: CurveStyle,
    pub hps: CurveStyle,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurveStyle {
    pub line_width: f32,
    pub dashed: bool,
    /// Draw each line as a monotone curve through the means of short spans of game time,
    /// rather than straight segments between samples.
    pub smooth: bool,
    pub palette: Vec<String>,
}

/// Labels over each operator on the board.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heads {
    pub enabled: bool,
    pub scale: f32,
    pub opacity: f32,
    pub background: String,
    pub text: TextStyle,
    /// Pixels at scale 1 the label is raised above its default place over the operator.
    pub offset_y: f32,
    pub fields: Columns,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Widgets {
    pub meter: Meter,
    pub status: Status,
    pub curve: Curve,
    pub heads: Heads,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub sample_hz: u32,
    pub camera_hz: u32,
    pub refresh_hz: u32,
    /// Also write the live snapshots to a JSONL archive.
    pub record_captures: bool,
    /// Seconds a finished battle's damage stays; 0 keeps it until the next battle starts.
    pub keep_seconds: u32,
    pub widgets: Widgets,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sample_hz: DEFAULT_SAMPLE_HZ,
            camera_hz: DEFAULT_CAMERA_HZ,
            refresh_hz: DEFAULT_REFRESH_HZ,
            record_captures: false,
            keep_seconds: 0,
            widgets: Widgets {
                meter: Meter {
                    common: Common::new(true, 0.01, 0.2),
                    title: TextStyle::new(15.0, true, ACCENT),
                    name: TextStyle::new(16.0, false, TEXT),
                    value: TextStyle::new(16.0, false, TEXT),
                    bar_color: "#26486E".into(),
                    columns: Columns {
                        damage: true,
                        dps: true,
                        hps: false,
                        share: true,
                    },
                    max_rows: 12,
                },
                status: Status {
                    common: Common::new(true, 0.01, 0.16),
                    text: TextStyle::new(13.0, false, DIM),
                },
                curve: Curve {
                    common: Common::new(false, 0.7, 0.05),
                    title: TextStyle::new(14.0, true, ACCENT),
                    axis: TextStyle::new(11.0, false, DIM),
                    metric: Metric::Dps,
                    dual_axis: false,
                    series: Series::Operators,
                    window_seconds: 60,
                    width: 360,
                    height: 160,
                    swap_axes: false,
                    dps: CurveStyle {
                        line_width: 2.0,
                        smooth: true,
                        dashed: false,
                        palette: [
                            "#F24891", "#50C5B7", "#49CFF5", "#FF8040", "#FFA74F", "#9534EB",
                            "#7CB342", "#FFD54F",
                        ]
                        .map(String::from)
                        .into(),
                    },
                    hps: CurveStyle {
                        line_width: 2.0,
                        smooth: true,
                        dashed: true,
                        palette: [
                            "#4ADE80", "#A3E635", "#2DD4BF", "#FACC15", "#22C55E", "#67E8F9",
                            "#FB7185", "#C084FC",
                        ]
                        .map(String::from)
                        .into(),
                    },
                },
                heads: Heads {
                    enabled: false,
                    scale: 1.0,
                    opacity: 1.0,
                    background: "#101418A0".into(),
                    text: TextStyle::new(13.0, true, TEXT),
                    offset_y: 0.0,
                    fields: Columns {
                        damage: true,
                        dps: true,
                        hps: false,
                        share: false,
                    },
                },
            },
        }
    }
}

impl Config {
    /// `value` merged over the defaults, clamped. Fails only for a value of the wrong type, such
    /// as text where a number belongs.
    pub fn from_value(value: Value) -> Result<Self, String> {
        let mut merged = serde_json::to_value(Self::default()).expect("defaults serialize");
        // Before independent line styles, HPS shared the width and smoothing.
        // The legacy palette controlled HPS only in single-axis healing mode.
        if let Some(curve) = value.pointer("/widgets/curve").and_then(Value::as_object)
            && !curve.contains_key("hps")
        {
            let hps = &mut merged["widgets"]["curve"]["hps"];
            for key in ["lineWidth", "smooth"] {
                if let Some(v) = curve.get(key) {
                    hps[key] = v.clone();
                }
            }
            if curve.get("metric").and_then(Value::as_str) == Some("hps")
                && curve.get("dualAxis").and_then(Value::as_bool) != Some(true)
                && let Some(palette) = curve.get("palette")
            {
                merge(&mut hps["palette"], palette.clone());
            }
        }
        merge(&mut merged, value);
        // Match the GUI's normalization when opening a hand-edited settings file directly.
        for (key, default) in [
            ("sampleHz", DEFAULT_SAMPLE_HZ),
            ("cameraHz", DEFAULT_CAMERA_HZ),
            ("refreshHz", DEFAULT_REFRESH_HZ),
        ] {
            if let Some(value) = merged.get_mut(key) {
                let hz = value
                    .as_f64()
                    .map_or(default, |n| n.round().clamp(1.0, f64::from(MAX_HZ)) as u32);
                *value = hz.into();
            }
        }
        let mut config: Self = serde_json::from_value(merged).map_err(|error| error.to_string())?;
        config.clamp();
        Ok(config)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if !value.is_object() {
            return Err("the configuration must be a JSON object".into());
        }
        Self::from_value(value)
    }

    fn clamp(&mut self) {
        self.keep_seconds = self.keep_seconds.min(3600);
        let w = &mut self.widgets;
        for (common, texts) in [
            (
                &mut w.meter.common,
                vec![&mut w.meter.title, &mut w.meter.name, &mut w.meter.value],
            ),
            (&mut w.status.common, vec![&mut w.status.text]),
            (
                &mut w.curve.common,
                vec![&mut w.curve.title, &mut w.curve.axis],
            ),
        ] {
            common.clamp();
            for text in texts {
                text.clamp();
            }
        }
        w.meter.max_rows = w.meter.max_rows.clamp(1, 32);
        let curve = &mut w.curve;
        curve.window_seconds = curve.window_seconds.clamp(10, 600);
        curve.width = curve.width.clamp(120, 1200);
        curve.height = curve.height.clamp(60, 800);
        for style in [&mut curve.dps, &mut curve.hps] {
            style.line_width = finite(style.line_width, 2.0).clamp(1.0, 6.0);
        }
        let heads = &mut w.heads;
        heads.scale = finite(heads.scale, 1.0).clamp(SCALE.0, SCALE.1);
        heads.opacity = finite(heads.opacity, 1.0).clamp(0.1, 1.0);
        heads.offset_y = finite(heads.offset_y, 0.0).clamp(-300.0, 300.0);
        heads.text.clamp();
    }

    /// The statistics pipe carries only sampling and recording changes; camera Hz uses its link.
    pub fn collector_changes(&self, previous: &Self) -> impl Iterator<Item = u8> {
        let sample = (self.sample_hz != previous.sample_hz).then_some(self.sample_hz as u8);
        let recording =
            (self.record_captures != previous.record_captures).then_some(if self.record_captures {
                RECORD_ON
            } else {
                RECORD_OFF
            });
        sample.into_iter().chain(recording)
    }

    /// The settings shared by a placed widget.
    pub fn common(&self, id: WidgetId) -> &Common {
        let w = &self.widgets;
        match id {
            WidgetId::Meter => &w.meter.common,
            WidgetId::Status => &w.status.common,
            WidgetId::Curve => &w.curve.common,
        }
    }

    pub fn common_mut(&mut self, id: WidgetId) -> &mut Common {
        let w = &mut self.widgets;
        match id {
            WidgetId::Meter => &mut w.meter.common,
            WidgetId::Status => &mut w.status.common,
            WidgetId::Curve => &mut w.curve.common,
        }
    }
}

/// A live form save omits placed coordinates the form did not edit.
#[derive(Debug, PartialEq)]
pub struct Update {
    pub revision: u64,
    config: Config,
    coordinates: [[bool; 5]; WidgetId::PLACED.len()],
}

impl Update {
    pub fn parse(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Payload {
            revision: u64,
            config: Value,
        }
        let Payload { revision, config } =
            serde_json::from_str(text).map_err(|error| error.to_string())?;
        if !config.is_object() {
            return Err("the configuration must be a JSON object".into());
        }
        let coordinates = WidgetId::PLACED.map(|id| {
            let widget = &config["widgets"][id.key()];
            ["x", "y", "scale", "dock", "dockY"].map(|key| widget.get(key).is_some())
        });
        Ok(Self {
            revision,
            config: Config::from_value(config)?,
            coordinates,
        })
    }

    /// A form save already persisted any explicit positions, so update those axes of an active
    /// drag's release baseline. Omitted axes may still have unreported movement.
    pub fn apply(
        mut self,
        current: &Config,
        mut drag: Option<(WidgetId, &mut Position)>,
    ) -> Config {
        for (id, [x, y, scale, dock, dock_y]) in WidgetId::PLACED.into_iter().zip(self.coordinates)
        {
            let previous = current.common(id);
            let next = self.config.common_mut(id);
            if !scale {
                next.scale = previous.scale;
            }
            let before = previous.position;
            let after = &mut next.position;
            if !x {
                after.x = before.x;
            }
            if !y {
                after.y = before.y;
            }
            if !dock {
                after.dock = before.dock;
            }
            if !dock_y {
                after.dock_y = before.dock_y;
            }
            if let Some((dragged, baseline)) = &mut drag
                && *dragged == id
            {
                if x {
                    baseline.x = after.x;
                }
                if y {
                    baseline.y = after.y;
                }
                if dock {
                    baseline.dock = after.dock;
                }
                if dock_y {
                    baseline.dock_y = after.dock_y;
                }
            }
        }
        self.config
    }
}

/// A report carries only the edited coordinates and the last form revision already applied.
pub fn layout_message(
    id: WidgetId,
    revision: u64,
    changes: impl IntoIterator<Item = (&'static str, f32)>,
) -> Option<String> {
    let fields: Map<String, Value> = changes
        .into_iter()
        .map(|(key, value)| (key.into(), round(value).into()))
        .collect();
    if fields.is_empty() {
        return None;
    }
    let layout = Map::from_iter([(id.key().into(), Value::Object(fields))]);
    let body = serde_json::json!({"revision": revision, "layout": layout});
    Some(format!("layout {body}"))
}

/// Four decimals: a 4K game's pixel is 1/2160 of its height.
fn round(value: f32) -> f64 {
    (f64::from(value) * 10_000.0).round() / 10_000.0
}

/// Objects merge by key. Palettes override slots, keeping the metric's
/// remaining default colors before switching to generated colors.
fn merge(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(base), Value::Object(patch)) => {
            for (key, value) in patch {
                match base.get_mut(&key) {
                    Some(slot) => merge(slot, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (Value::Array(defaults), Value::Array(colors)) if colors.len() < defaults.len() => {
            for (slot, color) in defaults.iter_mut().zip(colors) {
                *slot = color;
            }
        }
        (slot, patch) => *slot = patch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_independent_curve_styles_apply_to_the_correct_metric() {
        let legacy = Config::parse(r##"{"widgets":{"curve":{"metric":"hps","lineWidth":4,"smooth":false,"palette":["#ABCDEF"]}}}"##).unwrap().widgets.curve;
        assert_eq!(legacy.hps.palette[0], "#ABCDEF");
        assert_eq!(legacy.dps.palette[0], "#ABCDEF");
        assert_eq!(legacy.hps.line_width, 4.0);
        assert!(!legacy.hps.smooth && legacy.hps.dashed);
        let dual = Config::parse(
            r##"{"widgets":{"curve":{"dualAxis":true,"lineWidth":5,"palette":["#123456"]}}}"##,
        )
        .unwrap()
        .widgets
        .curve;
        assert_eq!(dual.hps.line_width, 5.0);
        assert_ne!(dual.hps.palette, dual.dps.palette);
        let styles = Config::parse(r##"{"widgets":{"curve":{"swapAxes":true,"lineWidth":8,"dashed":true,"hps":{"lineWidth":0,"smooth":false,"dashed":false,"palette":["#123456"]}}}}"##).unwrap().widgets.curve;
        assert!(styles.swap_axes && styles.dps.dashed && styles.dps.smooth);
        assert!(!styles.hps.dashed && !styles.hps.smooth);
        assert_eq!((styles.dps.line_width, styles.hps.line_width), (6.0, 1.0));
        assert_eq!(styles.hps.palette[0], "#123456");
    }

    #[test]
    fn a_partial_object_keeps_each_widgets_own_defaults() {
        let config = Config::parse(
            r##"{"keepSeconds":30,"widgets":{"meter":{"x":0.5,"title":{"size":20}},"curve":{"enabled":true}}}"##,
        )
        .unwrap();
        let defaults = Config::default();
        assert_eq!(config.keep_seconds, 30);
        assert_eq!(config.widgets.meter.common.position.x, 0.5);
        assert_eq!(
            config.widgets.meter.common.position.y,
            defaults.widgets.meter.common.position.y
        );
        assert_eq!(config.widgets.meter.title.size, 20.0);
        assert!(config.widgets.meter.title.bold);
        assert!(config.widgets.curve.common.enabled);
        // The curve keeps its own position, not the meter's.
        assert_eq!(
            config.widgets.curve.common.position.x,
            defaults.widgets.curve.common.position.x
        );
        assert_eq!(config.widgets.status, defaults.widgets.status);
    }

    #[test]
    fn out_of_range_numbers_are_clamped_and_wrong_types_rejected() {
        let config = Config::parse(
            r#"{"keepSeconds":99999,"widgets":{"meter":{"x":-1,"y":7,"scale":10,"opacity":0,"maxRows":0,"value":{"size":500}},"curve":{"palette":[],"windowSeconds":1}}}"#,
        )
        .unwrap();
        let meter = &config.widgets.meter;
        assert_eq!(config.keep_seconds, 3600);
        assert_eq!(
            (meter.common.position.x, meter.common.position.y),
            (0.0, 1.0)
        );
        assert_eq!((meter.common.scale, meter.common.opacity), (4.0, 0.1));
        assert_eq!((meter.max_rows, meter.value.size), (1, 72.0));
        assert_eq!(config.widgets.curve.window_seconds, 10);
        assert_eq!(config.widgets.curve.dps.palette.len(), 8);
        assert!(Config::parse(r#"{"widgets":{"meter":{"x":"left"}}}"#).is_err());
        assert!(Config::parse(r#"{"widgets":{"curve":{"metric":"fps"}}}"#).is_err());
        assert!(Config::parse("[]").is_err());
        let dual = Config::parse(r#"{"widgets":{"curve":{"dualAxis":true}}}"#).unwrap();
        assert!(dual.widgets.curve.dual_axis);
        assert!(
            !Config::parse(r#"{"widgets":{"curve":{"metric":"hps"}}}"#)
                .unwrap()
                .widgets
                .curve
                .dual_axis
        );
    }

    #[test]
    fn old_settings_and_live_saves_normalize_the_three_rates_independently() {
        let old = Config::parse(r#"{"widgets":{"meter":{"x":0.7}}}"#).unwrap();
        assert_eq!(
            (old.sample_hz, old.camera_hz, old.refresh_hz),
            (DEFAULT_SAMPLE_HZ, DEFAULT_CAMERA_HZ, DEFAULT_REFRESH_HZ)
        );
        assert!(!old.record_captures);
        let saved = Update::parse(
             r#"{"revision":3,"config":{"sampleHz":-7,"cameraHz":67.6,"refreshHz":300,"recordCaptures":true}}"#,
        )
        .unwrap()
        .apply(&old, None);
        assert_eq!(
            (saved.sample_hz, saved.camera_hz, saved.refresh_hz),
            (1, 68, MAX_HZ)
        );
        assert!(saved.record_captures);
        assert_eq!(saved.widgets.meter.common.position.x, 0.7);

        let config = Config::parse(r#"{"sampleHz":57.5,"refreshHz":"fast"}"#).unwrap();
        assert_eq!(
            (config.sample_hz, config.refresh_hz),
            (58, DEFAULT_REFRESH_HZ)
        );
    }

    #[test]
    fn only_changed_sampling_and_recording_settings_reach_the_child() {
        let before = Config::default();
        let sample = Config::parse(r#"{"sampleHz":10,"refreshHz":1}"#).unwrap();
        let record =
            Config::parse(r#"{"sampleHz":10,"refreshHz":100,"recordCaptures":true}"#).unwrap();
        let form = Config::parse(
            r#"{"sampleHz":10,"cameraHz":1000,"refreshHz":100,"recordCaptures":true}"#,
        )
        .unwrap();
        assert_eq!(form.camera_hz, MAX_HZ);
        assert!(sample.collector_changes(&before).eq([10]));
        assert!(record.collector_changes(&sample).eq([RECORD_ON]));
        assert!(form.collector_changes(&record).next().is_none());
        assert!(
            before
                .collector_changes(&form)
                .eq([DEFAULT_SAMPLE_HZ as u8, RECORD_OFF])
        );
    }

    #[test]
    fn colors_take_six_or_eight_hex_digits() {
        assert_eq!(Rgba::parse("#102030"), Some(Rgba::rgb(16, 32, 48)));
        assert_eq!(
            Rgba::parse("#102030C8"),
            Some(Rgba {
                r: 16,
                g: 32,
                b: 48,
                a: 200
            })
        );
        assert_eq!(Rgba::parse("102030"), None);
        assert_eq!(Rgba::parse("#1020"), None);
        assert_eq!(Rgba::parse("#10203G"), None);
        assert_eq!(Rgba::or("red", Rgba::rgb(1, 2, 3)), Rgba::rgb(1, 2, 3));
    }

    #[test]
    fn a_layout_report_cannot_restore_an_unedited_coordinate() {
        let moved = layout_message(WidgetId::Curve, 5, [("x", 0.123456), ("y", 0.5)]);
        assert_eq!(
            moved.as_deref(),
            Some(r#"layout {"layout":{"curve":{"x":0.1235,"y":0.5}},"revision":5}"#)
        );
        let scaled = layout_message(WidgetId::Curve, 6, [("scale", 1.25)]);
        assert_eq!(
            scaled.as_deref(),
            Some(r#"layout {"layout":{"curve":{"scale":1.25}},"revision":6}"#)
        );
        assert_eq!(layout_message(WidgetId::Curve, 7, []), None);
    }

    #[test]
    fn restoring_positions_resets_both_anchors_without_changing_scale() {
        let current = Config::parse(
            r#"{"widgets":{
            "meter":{"dock":2,"dockY":0.6,"scale":1.5,"x":0.7,"y":0.4},
            "status":{"dock":1,"scale":0.8},
            "curve":{"dock":3,"dockY":0.8}
        }}"#,
        )
        .unwrap();
        let saved = Update::parse(
            r#"{"revision":5,"config":{"widgets":{
            "meter":{"x":0.01,"y":0.2,"dock":0,"dockY":-1},
            "status":{"x":0.01,"y":0.16,"dock":0,"dockY":-1},
            "curve":{"x":0.7,"y":0.05,"dock":0,"dockY":-1}
        }}}"#,
        )
        .unwrap()
        .apply(&current, None);
        for id in WidgetId::PLACED {
            assert_eq!(
                saved.common(id).position,
                Config::default().common(id).position
            );
            assert_eq!(saved.common(id).scale, current.common(id).scale);
        }
    }

    #[test]
    fn a_form_update_retains_a_pending_drag_and_changes_only_the_requested_layout() {
        let current =
            Config::parse(r#"{"widgets":{"meter":{"x":0.7,"y":0.4,"scale":1.5,"maxRows":8}}}"#)
                .unwrap();
        let saved = Update::parse(
            r#"{"revision":2,"config":{"widgets":{"meter":{"maxRows":5,"scale":2}}}}"#,
        )
        .unwrap()
        .apply(&current, None);
        let meter = saved.common(WidgetId::Meter);
        assert_eq!(
            (meter.position.x, meter.position.y, meter.scale),
            (0.7, 0.4, 2.0)
        );
        assert_eq!(saved.widgets.meter.max_rows, 5);
        assert!(Update::parse(r#"{"revision":2,"config":[]}"#).is_err());
        assert!(
            Update::parse(r#"{"revision":2,"config":{"widgets":{"meter":{"x":"left"}}}}"#).is_err()
        );
    }
}
