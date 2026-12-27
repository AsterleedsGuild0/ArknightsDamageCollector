//! What each widget shows: a picture made of drawing operations in pixels, built from the board
//! and the configuration. Pure, so it builds and is tested on any host; `paint` draws it.
use crate::{
    capture::{self, Board},
    config::{Columns, Curve, CurveStyle, Heads, Meter, Metric, Rgba, Series, Status, TextStyle},
    text,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
    Rect {
        left,
        top,
        right,
        bottom,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Font {
    pub face: String,
    pub px: i32,
    pub bold: bool,
}

impl Font {
    fn of(style: &TextStyle, scale: f32) -> Self {
        let face = style.font.trim();
        Self {
            face: if face.is_empty() {
                text::font_face()
            } else {
                face
            }
            .to_owned(),
            px: px(style.size, scale).max(1),
            bold: style.bold,
        }
    }

    /// The height of a line of text in this font.
    fn line(&self) -> i32 {
        (self.px as f32 * 1.5).round() as i32
    }

    fn fitted(&self, text: &str, width: i32, measure: &mut impl Measure) -> Self {
        let mut font = self.clone();
        let measured = measure.width(text, self);
        if measured > width && measured > 0 {
            font.px = (self.px * width / measured).max(1);
            while font.px > 1 && measure.width(text, &font) > width {
                font.px -= 1;
            }
        }
        font
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Fill(Rect, Rgba),
    /// One line, vertically centered in `rect` and cut with an ellipsis if it does not fit.
    Text {
        rect: Rect,
        text: String,
        font: Font,
        color: Rgba,
        align: Align,
    },
    /// Connected segments.
    Line {
        points: Vec<(i32, i32)>,
        color: Rgba,
        width: i32,
        dashed: bool,
    },
}

/// A widget's content. Colors with alpha are drawn over the background; only the background is
/// see-through, and `opacity` fades the whole widget.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: i32,
    pub height: i32,
    pub background: Rgba,
    pub opacity: u8,
    pub ops: Vec<Op>,
}

impl Picture {
    fn new(width: i32, height: i32) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            background: Rgba::rgb(0, 0, 0),
            opacity: 255,
            ops: Vec::new(),
        }
    }

    /// Keep the estimate readable in a dock even when the chart also needs a duration.
    fn estimate_line(&mut self, pad: i32, title: &Font, color: Rgba, measure: &mut impl Measure) {
        let label = text::estimated();
        let font = title.fitted(label, self.width - 2 * pad, measure);
        self.text(
            rect(pad, pad, self.width - pad, pad + title.line()),
            label.into(),
            &font,
            color,
            Align::Left,
        );
    }

    fn text(&mut self, rect: Rect, text: String, font: &Font, color: Rgba, align: Align) {
        self.ops.push(Op::Text {
            rect,
            text,
            font: font.clone(),
            color,
            align,
        });
    }
}

/// Text widths, which only the system's fonts know.
pub trait Measure {
    fn width(&mut self, text: &str, font: &Font) -> i32;
}

fn px(value: f32, scale: f32) -> i32 {
    (value * scale).round() as i32
}

/// `1234567.8` as `1,234,568`.
pub fn grouped(value: f64) -> String {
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

fn per_second(value: Option<f64>) -> String {
    value.map_or_else(|| "-".into(), |value| text::per_second(&grouped(value)))
}

const TEXT: Rgba = Rgba::rgb(236, 238, 240);
const HEALING_BAR: Rgba = Rgba::rgb(29, 107, 74);
const HEALING_ACCENT: Rgba = Rgba::rgb(52, 211, 153);
const HEALING_TEXT: Rgba = Rgba::rgb(110, 231, 183);
const DPS_ACCENT: Rgba = Rgba::rgb(122, 162, 255);
const HPS_ACCENT: Rgba = Rgba::rgb(74, 222, 128);
const HEAD_DAMAGE: Rgba = Rgba::rgb(96, 165, 250);
const COPIES_ACCENT: Rgba = Rgba::rgb(252, 211, 77);

fn with_alpha(color: Rgba, alpha: u8) -> Rgba {
    Rgba { a: alpha, ..color }
}

fn is_muted_cell(text: &str) -> bool {
    matches!(text, "-" | "0" | "0/s" | "0/秒" | "0.0%" | "0%")
}

/// A column of a list: its header, the widest value it is sized for, and one cell per row.
struct Column {
    header: String,
    template: String,
    cells: Vec<String>,
    healing: bool,
}

struct MeterRow {
    name: String,
    damage: f64,
    healing: f64,
    active: bool,
}

/// The operators of the round, supporting DPS-only, HPS-only, and simultaneous DPS + HPS modes.
pub fn meter(board: &Board, cfg: &Meter, scale: f32, measure: &mut impl Measure) -> Picture {
    fitted_meter(board, cfg, scale, None, measure)
}

pub fn fitted_meter(
    board: &Board,
    cfg: &Meter,
    scale: f32,
    max_width: Option<i32>,
    measure: &mut impl Measure,
) -> Picture {
    let Columns {
        damage,
        dps,
        hps,
        share,
    } = cfg.columns;
    let show_damage = damage || dps;
    let hps_only = hps && !show_damage;
    let both_modes = show_damage && hps;

    let all_rows = board.display_rows();
    let ordered: Vec<capture::Row> = if hps_only {
        let mut healers: Vec<capture::Row> = all_rows
            .into_iter()
            .filter(|row| row.healing > 0.0 || row.hps.is_some_and(|rate| rate > 0.0))
            .collect();
        if healers.is_empty() {
            healers = board.display_rows();
        }
        healers.sort_by(|a, b| {
            b.healing
                .total_cmp(&a.healing)
                .then_with(|| b.hps.unwrap_or(-1.0).total_cmp(&a.hps.unwrap_or(-1.0)))
                .then_with(|| a.key.cmp(&b.key))
        });
        healers
    } else {
        all_rows
    };
    let rows: Vec<capture::Row> = ordered.into_iter().take(cfg.max_rows as usize).collect();

    let mut columns = Vec::new();
    // In HPS-only mode, prepend total healing so row totals sum to the header and explain Share %.
    if hps_only {
        columns.push(Column {
            header: text::healing().into(),
            template: grouped(12_345_678.0),
            cells: rows.iter().map(|row| grouped(row.healing)).collect(),
            healing: true,
        });
    }
    // Columns fit 12,345,678 damage and 99,999 per second, and widen for larger values.
    if damage {
        columns.push(Column {
            header: text::damage().into(),
            template: grouped(12_345_678.0),
            cells: rows.iter().map(|row| grouped(row.damage)).collect(),
            healing: false,
        });
    }
    let rates = |header: &str, healing: bool, rate: fn(&capture::Row) -> Option<f64>| Column {
        header: header.into(),
        template: per_second(Some(99_999.0)),
        cells: rows.iter().map(|row| per_second(rate(row))).collect(),
        healing,
    };
    if dps {
        columns.push(rates("DPS", false, |row| row.dps));
    }
    if hps {
        columns.push(rates("HPS", true, |row| row.hps));
    }
    if share {
        columns.push(Column {
            header: if both_modes {
                text::damage_share().into()
            } else {
                text::share().into()
            },
            template: "100.0%".into(),
            cells: rows
                .iter()
                .map(|row| {
                    let ratio = if hps_only {
                        row.healing_share
                    } else {
                        row.share
                    };
                    format!("{:.1}%", ratio * 100.0)
                })
                .collect(),
            healing: false,
        });
    }

    let heading = match (hps_only, both_modes, board.seconds()) {
        (true, _, Some(seconds)) => text::healing_after(seconds),
        (true, _, None) => text::healing().into(),
        (false, true, Some(seconds)) => text::damage_healing_after(seconds),
        (false, true, None) => text::damage_healing().into(),
        (false, false, Some(seconds)) => text::damage_after(seconds),
        (false, false, None) => text::damage().into(),
    };
    let summary = (!rows.is_empty()).then(|| {
        if hps_only {
            let mut text = grouped(board.total_healing());
            if let Some(rate) = board.recent_hps() {
                text.push_str(" · ");
                text.push_str(&per_second(Some(rate)));
            }
            text
        } else if both_modes {
            let mut text = grouped(board.total_damage());
            if let Some(rate) = board.recent_dps() {
                text.push_str(" · ");
                text.push_str(&per_second(Some(rate)));
            }
            if let Some(rate) = board.recent_hps().filter(|&rate| rate > 0.0) {
                text.push_str(" | HPS ");
                text.push_str(&per_second(Some(rate)));
            }
            text
        } else {
            let mut text = grouped(board.total_damage());
            if let Some(rate) = board.recent_dps() {
                text.push_str(" · ");
                text.push_str(&per_second(Some(rate)));
            }
            text
        }
    });

    let meter_rows: Vec<MeterRow> = rows
        .iter()
        .map(|row| {
            let base_name = text::operator(&row.key);
            let name = if let Some(index) = row.instance_index {
                format!("{base_name} #{index}")
            } else if row.card_uid.is_none() {
                let copies = board.unit_copies(&row.key);
                if copies > 1 {
                    format!("{base_name} ×{copies}")
                } else {
                    base_name.to_owned()
                }
            } else {
                base_name.to_owned()
            };
            let active = if hps_only {
                row.healing > 0.0 || row.hps.is_some_and(|rate| rate > 0.0)
            } else {
                row.damage > 0.0 || row.healing > 0.0
            };
            MeterRow {
                name,
                damage: row.damage,
                healing: row.healing,
                active,
            }
        })
        .collect();

    list(
        &text::qualify(&heading, board.estimated() && max_width.is_none()),
        board.estimated() && max_width.is_some(),
        summary.as_deref(),
        meter_rows,
        columns,
        [&cfg.title, &cfg.name, &cfg.value],
        Rgba::or(&cfg.bar_color, Rgba::rgb(38, 72, 110)),
        hps_only,
        both_modes,
        scale,
        max_width,
        measure,
    )
}

/// A titled table: each row a name, proportional bars (shared peak in dual mode), and right-aligned columns.
#[allow(clippy::too_many_arguments)]
fn list(
    heading: &str,
    estimate_line: bool,
    summary: Option<&str>,
    rows: Vec<MeterRow>,
    columns: Vec<Column>,
    [title, name, value]: [&TextStyle; 3],
    bar: Rgba,
    hps_only: bool,
    both_modes: bool,
    scale: f32,
    max_width: Option<i32>,
    measure: &mut impl Measure,
) -> Picture {
    let healing_value = Rgba::or(&value.color, HEALING_TEXT);
    let healing_header = Rgba::or(&title.color, HEALING_TEXT);
    let colors = [title, name, value].map(|style| Rgba::or(&style.color, TEXT));
    let [title, name, value] = [title, name, value].map(|style| Font::of(style, scale));
    let header = Font {
        px: (value.px * 3 / 4).max(1),
        bold: true,
        ..value.clone()
    };
    let summary_font = Font {
        px: (value.px * 4 / 5).max(1),
        bold: true,
        ..value.clone()
    };
    let (pad, inset, gap) = (px(10.0, scale), px(6.0, scale), (value.px * 3 / 4).max(1));
    let badge_height = if estimate_line { title.line() } else { 0 };
    let title_height = badge_height + title.line();
    let header_height = if rows.is_empty() || columns.is_empty() {
        0
    } else {
        header.line()
    };
    let row_height = name.line().max(value.line());
    let name_width = rows
        .iter()
        .map(|row| measure.width(&row.name, &name))
        .max()
        .unwrap_or(0)
        .clamp(5 * name.px, 12 * name.px);
    let widths: Vec<i32> = columns
        .iter()
        .map(|column| {
            let fixed = measure
                .width(&column.template, &value)
                .max(measure.width(&column.header, &header));
            column
                .cells
                .iter()
                .map(|cell| measure.width(cell, &value))
                .fold(fixed, i32::max)
        })
        .collect();
    let summary_width = summary.map_or(0, |text| measure.width(text, &summary_font) + gap);
    let content = inset + name_width + widths.iter().map(|width| gap + width).sum::<i32>() + inset;
    let width = (2 * pad + content).max(2 * pad + measure.width(heading, &title) + summary_width);
    let width = max_width.unwrap_or(width);
    let compact = max_width.is_some();
    let (rates, totals): (Vec<_>, Vec<_>) = columns
        .iter()
        .filter(|_| compact)
        .partition(|col| matches!(col.header.as_str(), "DPS" | "HPS"));
    let dense = rows.len() > 7 && !totals.is_empty();
    let mut summaries = Vec::new();
    if let Some(line) = summary.filter(|_| compact) {
        if measure.width(line, &summary_font) > width - pad * 2
            && let Some((total, rates)) = line.split_once(" · ").or_else(|| line.split_once(" | "))
        {
            summaries.extend([total, rates]);
        } else {
            summaries.push(line);
        }
    }
    let header_height = if compact {
        summaries.len() as i32 * summary_font.line()
    } else {
        header_height
    };
    let row_height = if compact {
        let lines = i32::from(!dense && !totals.is_empty()) + i32::from(!rates.is_empty());
        let name_height = if dense {
            summary_font.line()
        } else {
            name.line()
        };
        name_height + lines * summary_font.line() + px(4.0, scale)
    } else {
        row_height
    };
    let body = pad + title_height + header_height;
    let height = if rows.is_empty() {
        pad + title_height + pad
    } else {
        body + row_height * rows.len() as i32 + pad
    };
    let mut picture = Picture::new(width, height);
    let inner = width - 2 * pad;
    let bar_inset = px(2.0, scale);
    let accent_h = px(3.0, scale).max(2);
    let peak_damage = rows.iter().map(|row| row.damage).fold(0.0, f64::max);
    let peak_healing = rows.iter().map(|row| row.healing).fold(0.0, f64::max);
    let shared_peak = peak_damage.max(peak_healing);

    for (index, row) in rows.iter().enumerate() {
        let top = body + row_height * index as i32;
        if hps_only {
            let ratio = if peak_healing > 0.0 {
                (row.healing / peak_healing).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let length = (f64::from(inner) * ratio).round() as i32;
            if length > 0 {
                picture.ops.push(Op::Fill(
                    rect(
                        pad,
                        top + bar_inset,
                        pad + length,
                        top + row_height - bar_inset,
                    ),
                    HEALING_BAR,
                ));
            }
        } else {
            let denom = if both_modes { shared_peak } else { peak_damage };
            let ratio = if denom > 0.0 {
                (row.damage / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let length = (f64::from(inner) * ratio).round() as i32;
            if length > 0 {
                picture.ops.push(Op::Fill(
                    rect(
                        pad,
                        top + bar_inset,
                        pad + length,
                        top + row_height - bar_inset,
                    ),
                    bar,
                ));
            }
            if both_modes && row.healing > 0.0 && shared_peak > 0.0 {
                let heal_ratio = (row.healing / shared_peak).clamp(0.0, 1.0);
                let heal_len = (f64::from(inner) * heal_ratio).round() as i32;
                if heal_len > 0 {
                    let bottom = top + row_height - bar_inset;
                    picture.ops.push(Op::Fill(
                        rect(
                            pad,
                            (bottom - accent_h).max(top + bar_inset),
                            pad + heal_len,
                            bottom,
                        ),
                        with_alpha(HEALING_ACCENT, 220),
                    ));
                }
            }
        }
    }
    if compact {
        let left = pad + inset;
        let right = width - left;
        if estimate_line {
            picture.estimate_line(pad, &title, colors[0], measure);
        }
        let title_font = title.fitted(heading, inner, measure);
        picture.text(
            rect(pad, pad + badge_height, width - pad, pad + title_height),
            heading.into(),
            &title_font,
            colors[0],
            Align::Left,
        );
        for (index, line) in summaries.into_iter().enumerate() {
            let y = pad + title_height + index as i32 * summary_font.line();
            let font = summary_font.fitted(line, inner, measure);
            let color = if hps_only {
                healing_value
            } else {
                with_alpha(colors[2], 210)
            };
            picture.text(
                rect(pad, y, width - pad, y + summary_font.line()),
                line.into(),
                &font,
                color,
                Align::Left,
            );
        }
        for (index, row) in rows.iter().enumerate() {
            let mut y = body + row_height * index as i32;
            let name_font = if dense { &summary_font } else { &name };
            let total = totals
                .iter()
                .map(|col| col.cells[index].as_str())
                .collect::<Vec<_>>()
                .join("  ");
            let total_width = if dense {
                measure
                    .width(&total, &summary_font)
                    .min((right - left) * 72 / 100)
            } else {
                0
            };
            let name_end = if dense {
                right - total_width - gap / 2
            } else {
                right
            };
            let color = if row.active {
                colors[1]
            } else {
                with_alpha(colors[1], 132)
            };
            picture.text(
                rect(left, y, name_end, y + name_font.line()),
                row.name.clone(),
                name_font,
                color,
                Align::Left,
            );
            if !dense {
                y += name_font.line();
            }
            if !totals.is_empty() {
                let x = if dense { right - total_width } else { left };
                let font = summary_font.fitted(&total, right - x, measure);
                let color = if hps_only { healing_value } else { colors[2] };
                picture.text(
                    rect(x, y, right, y + summary_font.line()),
                    total,
                    &font,
                    color,
                    Align::Left,
                );
                y += summary_font.line();
            }
            for (n, col) in rates.iter().enumerate() {
                let rate = col.cells[index].split('/').next().unwrap_or("-");
                let label = format!("{} {rate}", col.header);
                let cell = if rates.len() == 1 {
                    right - left
                } else {
                    (right - left - gap / 2) / 2
                };
                let font = summary_font.fitted(&label, cell, measure);
                let (x, align) = if n == 0 {
                    (left, Align::Left)
                } else {
                    (right - cell, Align::Right)
                };
                let color = if col.healing {
                    healing_value
                } else {
                    colors[2]
                };
                picture.text(
                    rect(x, y, x + cell, y + summary_font.line()),
                    label,
                    &font,
                    color,
                    align,
                );
            }
        }
        return picture;
    }
    picture.text(
        rect(
            pad,
            pad,
            (width - pad - summary_width).max(pad),
            pad + title_height,
        ),
        heading.into(),
        &title,
        colors[0],
        Align::Left,
    );
    if let Some(summary) = summary {
        let summary_color = if hps_only {
            healing_value
        } else {
            with_alpha(colors[2], 210)
        };
        picture.text(
            rect(pad, pad, width - pad, pad + title_height),
            summary.into(),
            &summary_font,
            summary_color,
            Align::Right,
        );
    }
    let mut column_x = Vec::with_capacity(columns.len());
    let mut x = pad + inset + name_width;
    for width in &widths {
        x += gap;
        column_x.push((x, x + width));
        x += width;
    }
    if header_height > 0 {
        let top = pad + title_height;
        for (column, &(left, right)) in columns.iter().zip(&column_x) {
            let header_color = if column.healing {
                with_alpha(healing_header, 220)
            } else {
                colors[0]
            };
            picture.text(
                rect(left, top, right, top + header_height),
                column.header.clone(),
                &header,
                header_color,
                Align::Right,
            );
        }
    }
    let muted_name = with_alpha(colors[1], 132);
    let muted_value = with_alpha(colors[2], 115);
    for (index, row) in rows.into_iter().enumerate() {
        let top = body + row_height * index as i32;
        let bottom = top + row_height;
        picture.text(
            rect(pad + inset, top, pad + inset + name_width, bottom),
            row.name,
            &name,
            if row.active { colors[1] } else { muted_name },
            Align::Left,
        );
        for (column, &(left, right)) in columns.iter().zip(&column_x) {
            let cell = &column.cells[index];
            let cell_color = if is_muted_cell(cell) {
                muted_value
            } else if column.healing {
                healing_value
            } else {
                colors[2]
            };
            picture.text(
                rect(left, top, right, bottom),
                cell.clone(),
                &value,
                cell_color,
                Align::Right,
            );
        }
    }
    picture
}

/// A label over an operator: top accent bar, optional multi-copy badge, and chosen figures one per
/// line with labels left-aligned and values right-aligned; `None` when no figure is chosen.
pub fn head(
    row: &capture::Row,
    cfg: &Heads,
    scale: f32,
    copies: usize,
    measure: &mut impl Measure,
) -> Option<Picture> {
    let Columns {
        damage,
        dps,
        hps,
        share,
    } = cfg.fields;
    let show_damage = damage || dps;
    let hps_only = hps && !show_damage;
    let both_modes = show_damage && hps;
    let share_uses_healing = hps_only || (both_modes && row.damage <= 0.0 && row.healing > 0.0);

    let mut lines: Vec<(&str, String, bool)> = Vec::new();
    if hps_only {
        lines.push((text::healing(), grouped(row.healing), true));
    }
    if damage {
        lines.push((text::damage(), grouped(row.damage), false));
    }
    if dps {
        lines.push(("DPS", per_second(row.dps), false));
    }
    if hps {
        lines.push(("HPS", per_second(row.hps), true));
    }
    if share {
        let label = if both_modes {
            if share_uses_healing {
                text::healing_share()
            } else {
                text::damage_share()
            }
        } else {
            text::share()
        };
        let ratio = if share_uses_healing {
            row.healing_share
        } else {
            row.share
        };
        lines.push((label, format!("{:.1}%", ratio * 100.0), share_uses_healing));
    }
    if lines.is_empty() {
        return None;
    }
    let font = Font::of(&cfg.text, scale);
    let copies_font = Font {
        px: (font.px * 4 / 5).max(8),
        bold: true,
        ..font.clone()
    };
    let copies_text = match (row.estimated, copies > 1) {
        (true, true) => Some(text::qualify(&text::copies_badge(copies), true).into_owned()),
        (true, false) => Some(text::estimated().to_owned()),
        (false, true) => Some(text::copies_badge(copies)),
        (false, false) => None,
    };
    let copies_height = copies_text.as_ref().map_or(0, |_| copies_font.line());
    let accent_h = px(2.0, scale).max(2);
    let (horizontal, vertical, gap) = (px(6.0, scale), px(3.0, scale), px(8.0, scale));
    let (mut names, mut values) = (0, 0);
    for (name, value, _) in &lines {
        names = names.max(measure.width(name, &font));
        values = values.max(measure.width(value, &font));
    }
    let copies_width = copies_text
        .as_ref()
        .map_or(0, |badge| measure.width(badge, &copies_font));
    let content_width = (names + gap + values).max(copies_width);
    let width = horizontal * 2 + content_width;
    let height = accent_h + 2 * vertical + copies_height + font.line() * lines.len() as i32;
    let color = Rgba::or(&cfg.text.color, TEXT);
    let label_color = with_alpha(color, 200);
    let muted_color = with_alpha(color, 128);
    let mut picture = Picture::new(width, height);

    if hps_only || (both_modes && row.damage <= 0.0 && row.healing > 0.0) {
        picture
            .ops
            .push(Op::Fill(rect(0, 0, width, accent_h), HPS_ACCENT));
    } else if both_modes && row.damage > 0.0 && row.healing > 0.0 {
        let ratio = (row.damage / (row.damage + row.healing)).clamp(0.2, 0.8);
        let dmg_w = (f64::from(width) * ratio).round() as i32;
        picture
            .ops
            .push(Op::Fill(rect(0, 0, dmg_w, accent_h), HEAD_DAMAGE));
        picture
            .ops
            .push(Op::Fill(rect(dmg_w, 0, width, accent_h), HPS_ACCENT));
    } else {
        picture
            .ops
            .push(Op::Fill(rect(0, 0, width, accent_h), HEAD_DAMAGE));
    }

    let mut top = accent_h + vertical;
    if let Some(badge) = copies_text {
        picture.text(
            rect(horizontal, top, width - horizontal, top + copies_height),
            badge,
            &copies_font,
            COPIES_ACCENT,
            Align::Center,
        );
        top += copies_height;
    }
    let value_left = horizontal + content_width - values;
    for (name, value, is_healing) in lines {
        let bottom = top + font.line();
        picture.text(
            rect(horizontal, top, horizontal + names, bottom),
            name.into(),
            &font,
            label_color,
            Align::Left,
        );
        let value_color = if is_muted_cell(&value) {
            muted_color
        } else if is_healing {
            Rgba::or(&cfg.text.color, HEALING_TEXT)
        } else {
            color
        };
        picture.text(
            rect(value_left, top, value_left + values, bottom),
            value,
            &font,
            value_color,
            Align::Right,
        );
        top = bottom;
    }
    Some(picture)
}

/// One line of collector status, with an optional phase color indicator dot.
pub fn status(
    line: &str,
    cfg: &Status,
    scale: f32,
    dot_color: Option<Rgba>,
    max_width: Option<i32>,
    measure: &mut impl Measure,
) -> Picture {
    let font = Font::of(&cfg.text, scale);
    let (horizontal, vertical) = (px(8.0, scale), px(4.0, scale));
    let dot = if dot_color.is_some() {
        px(7.0, scale).max(4)
    } else {
        0
    };
    let dot_gap = if dot_color.is_some() {
        px(6.0, scale).max(3)
    } else {
        0
    };
    // A long error, such as one with a path, is cut rather than stretched across the game.
    let text_width = measure.width(line, &font).min(60 * font.px);
    let width = max_width.unwrap_or(text_width + dot + dot_gap + 2 * horizontal);
    let height = font.line() + 2 * vertical;
    let mut picture = Picture::new(width, height);
    if let Some(color) = dot_color {
        let dot_top = vertical + (font.line() - dot) / 2;
        picture.ops.push(Op::Fill(
            rect(horizontal, dot_top, horizontal + dot, dot_top + dot),
            color,
        ));
    }
    picture.text(
        rect(
            horizontal + dot + dot_gap,
            vertical,
            width - horizontal,
            height - vertical,
        ),
        line.into(),
        &font,
        Rgba::or(&cfg.text.color, TEXT),
        Align::Left,
    );
    picture
}

// Missing rates mark a break. Removing them would draw a line across an unobserved interval.
type CurvePoints = Vec<(f64, Option<f64>)>;

struct CurveEntry {
    label: String,
    color: Rgba,
    healing: bool,
    points: CurvePoints,
}

fn line_style(cfg: &Curve, healing: bool) -> &CurveStyle {
    if healing { &cfg.hps } else { &cfg.dps }
}

struct ChartAxis {
    ceiling: f64,
    ticks: [String; 3],
    width: i32,
    legend_width: i32,
    row: i32,
}

/// A line over time per series, edge-to-edge on observed time, with single or dual DPS/HPS Y-axes.
pub fn curve(
    board: &Board,
    cfg: &Curve,
    scale: f32,
    max_width: Option<i32>,
    measure: &mut impl Measure,
) -> Picture {
    let (mut title, mut axis) = (Font::of(&cfg.title, scale), Font::of(&cfg.axis, scale));
    if let Some(width) = max_width {
        title.px = title.px.min(width / 9);
        axis.px = axis.px.min(width / 12);
    }
    let axis_title = Font {
        px: (axis.px * 9 / 10).max(8),
        bold: true,
        ..axis.clone()
    };
    let axis_color = Rgba::or(&cfg.axis.color, TEXT);
    let (pad, gap) = (px(8.0, scale), px(8.0, scale));
    let y_gap = px(6.0, scale).max(3);
    let (plot_width, plot_height) = (
        px(cfg.width as f32, scale).max(1),
        px(cfg.height as f32, scale).max(1),
    );
    let window = f64::from(cfg.window_seconds).max(1.0);
    let (start, entries, dual_active, metric) = series_for(board, cfg);
    let latest = entries
        .iter()
        .flat_map(|entry| entry.points.iter().map(|&(seconds, _)| seconds))
        .fold(start, f64::max);
    let observed = (latest - start).max(0.0);
    let span = if observed > 0.0 {
        observed.min(window).max(1.0)
    } else {
        window
    };

    // Keep series identity independent of physical placement, even when only one rate is live.
    let side = |healing: bool| usize::from(healing != cfg.swap_axes);
    let mut counts = [0, 0];
    let mut maxima = [0.0_f64; 2];
    for entry in &entries {
        let index = side(entry.healing);
        counts[index] += 1;
        maxima[index] = entry
            .points
            .iter()
            .filter_map(|&(_, v)| v)
            .fold(maxima[index], f64::max);
    }

    // Reserve room for the plot even with large totals on both axes.
    let axis_limit = max_width.map_or(i32::MAX, |width| {
        (width - 2 * pad - 24) / if dual_active { 2 } else { 1 } - y_gap
    });
    let format_tick = |value: f64, measure: &mut dyn Measure| {
        let num = grouped(value);
        let full = if metric != Metric::Damage {
            text::per_second(&num)
        } else {
            num.clone()
        };
        if max_width.is_none() || measure.width(&full, &axis) <= axis_limit {
            return full;
        }
        for (divisor, suffix) in [(1e9, "G"), (1e6, "M"), (1e3, "k")] {
            if value >= divisor {
                return format!("{}{suffix}", value / divisor);
            }
        }
        num
    };
    let rows = counts[0].max(counts[1]);
    let mut legend_font = axis.clone();
    legend_font.px = axis
        .px
        .min((plot_height * 2 / (3 * rows.max(1))).max(px(9.0, scale).max(1)));
    let swatch = px(18.0, scale).max(3);
    let mut axes = [0, 1].map(|index| {
        let ceiling = nice(maxima[index]);
        let active = dual_active || index == side(metric == Metric::Hps);
        let ticks = [ceiling, ceiling / 2.0, 0.0].map(|value| {
            if active {
                format_tick(value, measure)
            } else {
                String::new()
            }
        });
        let mut width = 0;
        if active {
            for tick in &ticks {
                width = width.max(measure.width(tick, &axis));
            }
            if dual_active {
                let label = if index == side(true) { "HPS" } else { "DPS" };
                width = width.max(measure.width(label, &axis_title));
            }
            width = width.min(axis_limit.max(1)) + y_gap;
        }
        ChartAxis {
            ceiling,
            ticks,
            width,
            legend_width: 0,
            row: 0,
        }
    });
    if max_width.is_none() {
        for entry in &entries {
            let width = &mut axes[side(entry.healing)].legend_width;
            let label = measure.width(&entry.label, &legend_font).min(10 * axis.px);
            *width = (*width).max(label + swatch + gap / 2 + gap);
        }
    }
    let estimate_line = max_width.is_some() && board.estimated();
    let badge_height = if estimate_line { title.line() } else { 0 };
    let top_tick_half = axis.line() / 2;
    let axis_header_height = if dual_active {
        axis_title.line() + top_tick_half + px(2.0, scale)
    } else {
        top_tick_half + px(2.0, scale)
    };
    let legend_height = legend_font.line() * rows;
    let title_text = if dual_active {
        text::dual_axis()
    } else {
        text::metric(metric)
    };
    let title_text = text::qualify(title_text, board.estimated() && !estimate_line);
    let duration_text = text::seconds(cfg.window_seconds);
    let header_min_width =
        2 * pad + measure.width(&title_text, &title) + gap + measure.width(&duration_text, &title);
    // This is an upper bound, even when the battle is only a few seconds old.
    let stack_limit = max_width.is_some_and(|width| width < header_min_width);
    let title_height = badge_height + title.line() * if stack_limit { 2 } else { 1 };
    let plot_top = pad + title_height + axis_header_height;
    let [left, right] = axes.each_ref().map(|a| pad + a.width + a.legend_width);
    let width = max_width.unwrap_or((left + plot_width + right).max(header_min_width));
    let plot_width = max_width.map_or(plot_width, |w| (w - left - right).max(1));
    let height = if max_width.is_some() {
        plot_top + plot_height + top_tick_half + gap + legend_height + pad
    } else {
        plot_top + (plot_height + top_tick_half).max(legend_height) + pad
    };
    let mut picture = Picture::new(width, height);
    let plot = rect(left, plot_top, left + plot_width, plot_top + plot_height);

    let mut grid = axis_color;
    grid.a /= 3;
    for step in 0..=4 {
        let y = plot.top + (plot_height - 1) * step / 4;
        picture
            .ops
            .push(Op::Fill(rect(plot.left, y, plot.right, y + 1), grid));
    }
    for (index, column) in axes.iter_mut().enumerate() {
        if column.width == 0 {
            continue;
        }
        let (x, start, end, align) = if index == 0 {
            (
                plot.left,
                plot.left - column.width,
                plot.left - y_gap,
                Align::Right,
            )
        } else {
            (
                plot.right - 1,
                plot.right + y_gap,
                plot.right + column.width,
                Align::Left,
            )
        };
        let mut color = axis_color;
        if dual_active {
            let (label, accent) = if index == side(true) {
                ("HPS", HPS_ACCENT)
            } else {
                ("DPS", DPS_ACCENT)
            };
            color = accent;
            picture.ops.push(Op::Fill(
                rect(x, plot.top, x + 1, plot.bottom),
                with_alpha(color, 128),
            ));
            let y = pad + title_height;
            picture.text(
                rect(start, y, end, y + axis_title.line()),
                label.into(),
                &axis_title,
                color,
                align,
            );
        }
        for (tick, y, min_lines, tint) in [
            (0, plot.top, 0, color),
            (1, plot.top + plot_height / 2, 3, with_alpha(color, 185)),
            (2, plot.bottom, 2, with_alpha(color, 165)),
        ] {
            if plot_height >= axis.line() * min_lines {
                picture.text(
                    rect(start, y - top_tick_half, end, y + top_tick_half),
                    std::mem::take(&mut column.ticks[tick]),
                    &axis,
                    tint,
                    align,
                );
            }
        }
    }
    // A smooth line runs through the mean of each bucket of game time a few pixels wide. Buckets
    // follow the game clock, so they stay put while the plot scrolls, and their length is a power
    // of two, so it changes only when the observed span doubles.
    let bucket = entries
        .iter()
        .any(|e| line_style(cfg, e.healing).smooth)
        .then(|| {
            let seconds = span * f64::from(px(SMOOTH_PITCH, scale).max(1)) / f64::from(plot_width);
            2f64.powf(seconds.log2().floor())
        });
    let (right, bottom) = (f64::from(plot_width - 1), f64::from(plot_height - 1));
    for entry in &entries {
        let style = line_style(cfg, entry.healing);
        let ceiling = axes[side(entry.healing)].ceiling;
        let place = |(seconds, value): (f64, f64)| {
            (
                ((seconds - start) / span * right).clamp(0.0, right),
                (value / ceiling).clamp(0.0, 1.0) * bottom,
            )
        };
        for segment in entry
            .points
            .split(|(_, value)| value.is_none())
            .filter(|part| part.len() >= 2)
        {
            let observed = segment
                .iter()
                .filter_map(|&(seconds, value)| Some((seconds, value?)));
            let line = match bucket.filter(|_| style.smooth) {
                Some(bucket) => monotone(
                    &knots(&observed.collect::<Vec<_>>(), bucket)
                        .into_iter()
                        .map(place)
                        .collect::<Vec<_>>(),
                ),
                None => observed.map(place).collect(),
            };
            let points = pixel_line(line.into_iter().map(|(x, y)| {
                (
                    plot.left + x.round() as i32,
                    plot.bottom - 1 - y.round() as i32,
                )
            }));
            picture.ops.push(Op::Line {
                points,
                color: entry.color,
                width: px(style.line_width, scale).max(1),
                dashed: style.dashed,
            });
        }
    }

    let title_color = Rgba::or(&cfg.title.color, TEXT);
    if estimate_line {
        picture.estimate_line(pad, &title, title_color, measure);
    }
    let title_end = if stack_limit {
        width - pad
    } else {
        width - pad - gap - measure.width(&duration_text, &title)
    };
    let heading_font = if stack_limit {
        title.fitted(&title_text, title_end - pad, measure)
    } else {
        title.clone()
    };
    let duration_font = if stack_limit {
        title.fitted(&duration_text, width - 2 * pad, measure)
    } else {
        title.clone()
    };
    picture.text(
        rect(
            pad,
            pad + badge_height,
            title_end,
            pad + badge_height + title.line(),
        ),
        title_text.into_owned(),
        &heading_font,
        title_color,
        Align::Left,
    );
    picture.text(
        rect(
            pad,
            pad + title_height - title.line(),
            width - pad,
            pad + title_height,
        ),
        duration_text,
        &duration_font,
        title_color,
        Align::Right,
    );

    let legend_top = if max_width.is_some() {
        plot.bottom + top_tick_half + gap
    } else {
        plot.top
    };
    for entry in entries {
        let index = side(entry.healing);
        let column = &mut axes[index];
        let available = if max_width.is_none() {
            column.legend_width - gap
        } else if dual_active {
            (width - 2 * pad - gap) / 2
        } else {
            width - 2 * pad
        };
        let top = legend_top + legend_font.line() * column.row;
        column.row += 1;
        let bottom = top + legend_font.line();
        let start = if index == 0 {
            pad
        } else {
            width - pad - available
        };
        let end = start + available;
        let swatch = swatch.min(available / 2);
        let (x, label, align) = if index == 0 {
            (
                start,
                rect(start + swatch + gap / 2, top, end, bottom),
                Align::Left,
            )
        } else {
            (
                end - swatch,
                rect(start, top, end - swatch - gap / 2, bottom),
                Align::Right,
            )
        };
        let style = line_style(cfg, entry.healing);
        let thickness = px(style.line_width, scale).max(1);
        let middle = top + (legend_font.line() - thickness) / 2;
        let mut stroke = |a, b| {
            picture.ops.push(Op::Fill(
                rect(a, middle, b, middle + thickness),
                entry.color,
            ))
        };
        if style.dashed {
            let dash = swatch * 2 / 5;
            stroke(x, x + dash);
            stroke(x + swatch - dash, x + swatch);
        } else {
            stroke(x, x + swatch);
        }
        let mut name = legend_font.fitted(&entry.label, label.right - label.left, measure);
        name.px = name.px.max(legend_font.px.min(px(9.0, scale)));
        picture.text(label, entry.label, &name, axis_color, align);
    }
    picture
}

/// Reduce one continuous stroke only. Keep the entry, extrema in time order,
/// and exit of each pixel column so adjacent columns still connect correctly.
fn pixel_line(points: impl Iterator<Item = (i32, i32)>) -> Vec<(i32, i32)> {
    let mut points = points.enumerate().peekable();
    let mut line = Vec::new();
    while let Some((start, (x, y))) = points.next() {
        line.push((x, y));
        let mut low = (start, y);
        let mut high = low;
        let mut last = low;
        while let Some((i, (_, y))) = points.next_if(|(_, (next, _))| *next == x) {
            last = (i, y);
            if y < low.1 {
                low = last;
            } else if y > high.1 {
                high = last;
            }
        }
        if high.0 < low.0 {
            std::mem::swap(&mut low, &mut high);
        }
        for (i, y) in [low, high] {
            if i != start && i != last.0 {
                line.push((x, y));
            }
        }
        if last.0 != start {
            line.push((x, last.1));
        }
    }
    line
}

// Interleave the two palettes on the hue wheel without cycling back to
// configured colors when a session has more contributors than color slots.
fn extra_color(index: usize, healing: bool) -> Rgba {
    let slot = index * 2 + usize::from(healing);
    let hue = (slot * 137 + 210) % 360;
    let ramp = ((hue % 60) * 172 / 60) as u8;
    let (up, down) = (76 + ramp, 248 - ramp);
    match hue / 60 {
        0 => Rgba::rgb(248, up, 76),
        1 => Rgba::rgb(down, 248, 76),
        2 => Rgba::rgb(76, 248, up),
        3 => Rgba::rgb(76, down, 248),
        4 => Rgba::rgb(up, 76, 248),
        _ => Rgba::rgb(248, 76, down),
    }
}

fn series_for(board: &Board, cfg: &Curve) -> (f64, Vec<CurveEntry>, bool, Metric) {
    let samples = board.samples();
    let primary = if cfg.dual_axis {
        Metric::Dps
    } else {
        cfg.metric
    };
    let (Some(first), Some(last)) = (samples.front(), samples.back()) else {
        return (0.0, Vec::new(), false, primary);
    };
    let start = (last.seconds - f64::from(cfg.window_seconds)).max(first.seconds);
    let from = samples.partition_point(|s| s.seconds < start);
    let mut entries = Vec::new();
    let mut add = |key: Option<&str>, metric: Metric, label: &str, color| {
        let points = match metric {
            Metric::Damage => samples
                .range(from..)
                .map(|sample| {
                    let value = match key {
                        Some(key) => sample.damage.get(key).copied(),
                        None => Some(sample.damage.values().sum()),
                    };
                    (sample.seconds, value.map(|v| v.max(0.0)))
                })
                .collect(),
            Metric::Dps | Metric::Hps => {
                capture::rates(samples, from, key, metric == Metric::Hps).collect()
            }
        };
        entries.push(CurveEntry {
            label: label.to_owned(),
            color,
            healing: metric == Metric::Hps,
            points,
        });
    };
    if cfg.series == Series::Total {
        if cfg.dual_axis {
            add(
                None,
                Metric::Dps,
                "DPS",
                Rgba::or(&cfg.dps.palette[0], TEXT),
            );
            add(
                None,
                Metric::Hps,
                "HPS",
                Rgba::or(&cfg.hps.palette[0], TEXT),
            );
        } else {
            add(
                None,
                primary,
                text::total(),
                Rgba::or(&line_style(cfg, primary == Metric::Hps).palette[0], TEXT),
            );
        }
    } else {
        // Every operator has a damage row, including pure healers. Iterate
        // that ID-ordered roster, not the ranked meter or the session palette.
        for (key, &damage) in &last.damage {
            let healing = capture::total(&last.healing, key);
            for (axis, value) in [damage, healing].into_iter().enumerate() {
                let heal = axis == 1;
                if value <= 0.0 || (!cfg.dual_axis && heal != (primary == Metric::Hps)) {
                    continue;
                }
                let index = board.chart_colors[axis][key];
                let color = line_style(cfg, heal)
                    .palette
                    .get(index)
                    .map(|value| Rgba::or(value, TEXT));
                let metric = if heal { Metric::Hps } else { primary };
                add(
                    Some(key),
                    metric,
                    text::operator(key),
                    color.unwrap_or_else(|| extra_color(index, heal)),
                );
            }
        }
    }
    if cfg.dual_axis {
        let active = |healing| {
            entries.iter().any(|entry| {
                entry.healing == healing && entry.points.iter().any(|(_, value)| value.is_some())
            })
        };
        let healing = active(true);
        if active(false) && healing {
            return (start, entries, true, primary);
        }
        entries.retain(|entry| entry.healing == healing);
        if healing {
            return (start, entries, false, Metric::Hps);
        }
    }
    (start, entries, false, primary)
}

/// The widest a smoothing bucket spans on the plot, in pixels at scale 1.
const SMOOTH_PITCH: f32 = 8.0;

/// The mean of each bucket of `bucket` game seconds, between the exact first and last points.
/// Times increase strictly.
fn knots(points: &[(f64, f64)], bucket: f64) -> Vec<(f64, f64)> {
    fn push(knots: &mut Vec<(f64, f64)>, knot: (f64, f64)) {
        if knots.last().is_none_or(|last| knot.0 > last.0) {
            knots.push(knot);
        }
    }
    let (Some(&first), Some(&last)) = (points.first(), points.last()) else {
        return Vec::new();
    };
    let mut knots = vec![first];
    let mut current = (first.0 / bucket).floor();
    let (mut seconds, mut value, mut count) = (0.0, 0.0, 0.0);
    for &(at, v) in points {
        let index = (at / bucket).floor();
        if index != current {
            push(&mut knots, (seconds / count, value / count));
            (seconds, value, count) = (0.0, 0.0, 0.0);
            current = index;
        }
        (seconds, value, count) = (seconds + at, value + v, count + 1.0);
    }
    push(&mut knots, (seconds / count, value / count));
    push(&mut knots, last);
    knots
}

/// Steffen's monotone cubic through `knots`, which increase strictly in x, at every whole x
/// between them. Between two knots it stays within their values: a rate never dips below zero,
/// bulges above a peak or turns back.
fn monotone(knots: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let n = knots.len();
    if n < 3 {
        return knots.to_vec();
    }
    let slope = |k: usize| (knots[k + 1].1 - knots[k].1) / (knots[k + 1].0 - knots[k].0);
    let mut tangents = vec![0.0; n];
    for k in 1..n - 1 {
        let (s0, s1) = (slope(k - 1), slope(k));
        if s0 * s1 > 0.0 {
            let (h0, h1) = (knots[k].0 - knots[k - 1].0, knots[k + 1].0 - knots[k].0);
            let p = (s0 * h1 + s1 * h0) / (h0 + h1);
            tangents[k] = s0.signum() * (2.0 * s0.abs()).min(2.0 * s1.abs()).min(p.abs());
        }
    }
    tangents[0] = (3.0 * slope(0) - tangents[1]) / 2.0;
    tangents[n - 1] = (3.0 * slope(n - 2) - tangents[n - 2]) / 2.0;
    let mut line = Vec::new();
    for k in 0..n - 1 {
        let ((x0, y0), (x1, y1)) = (knots[k], knots[k + 1]);
        let h = x1 - x0;
        line.push(knots[k]);
        let mut x = x0.floor() + 1.0;
        while x < x1 {
            let t = (x - x0) / h;
            let (t2, t3) = (t * t, t * t * t);
            let y = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
                + (t3 - 2.0 * t2 + t) * h * tangents[k]
                + (3.0 * t2 - 2.0 * t3) * y1
                + (t3 - t2) * h * tangents[k + 1];
            line.push((x, y));
            x += 1.0;
        }
    }
    line.push(knots[n - 1]);
    line
}

/// The smallest 1, 2 or 5 times a power of ten that is at least `value`; 1 for nothing.
fn nice(value: f64) -> f64 {
    if value.is_nan() || value <= 1.0 {
        return 1.0;
    }
    let unit = 10f64.powf(value.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|factor| factor * unit)
        .find(|nice| *nice >= value)
        .unwrap_or(10.0 * unit)
}

/// Marks a widget in edit mode: a border and its name in a tab at the top right.
pub fn decorate(
    picture: &mut Picture,
    label: &str,
    scale: f32,
    compact: bool,
    measure: &mut impl Measure,
) {
    const MARK: Rgba = Rgba::rgb(0, 230, 118);
    let font = Font {
        face: text::font_face().into(),
        px: px(12.0, scale).max(1),
        bold: true,
    };
    let (padding, border) = (px(4.0, scale), px(2.0, scale).max(1));
    let mut tab_width = measure.width(label, &font) + 2 * padding;
    if compact {
        // Reserve a header in a narrow strip so the edit tab cannot cover the numbers.
        tab_width = picture.width;
        let dy = font.line();
        picture.height += dy;
        for op in &mut picture.ops {
            match op {
                Op::Text { rect, .. } | Op::Fill(rect, _) => {
                    rect.top += dy;
                    rect.bottom += dy;
                }
                Op::Line { points, .. } => {
                    for (_, y) in points {
                        *y += dy;
                    }
                }
            }
        }
    }
    picture.width = picture.width.max(tab_width);
    let (width, height) = (picture.width, picture.height);
    let tab = rect(width - tab_width, 0, width, font.line());
    picture.ops.extend([
        Op::Fill(rect(0, 0, width, border), MARK),
        Op::Fill(rect(0, height - border, width, height), MARK),
        Op::Fill(rect(0, 0, border, height), MARK),
        Op::Fill(rect(width - border, 0, width, height), MARK),
        Op::Fill(tab, MARK),
    ]);
    picture.text(
        rect(tab.left + padding, tab.top, tab.right - padding, tab.bottom),
        label.into(),
        &font,
        Rgba::rgb(16, 20, 24),
        Align::Left,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capture::Sample, config::Config};

    /// Every character as wide as half the font size.
    struct Fixed;

    impl Measure for Fixed {
        fn width(&mut self, text: &str, font: &Font) -> i32 {
            text.chars().count() as i32 * font.px / 2
        }
    }

    fn texts(picture: &Picture) -> Vec<&str> {
        picture
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn lines(picture: &Picture) -> Vec<&Vec<(i32, i32)>> {
        picture
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Line { points, .. } => Some(points),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn groups_thousands() {
        assert_eq!(grouped(0.4), "0");
        assert_eq!(grouped(999.5), "1,000");
        assert_eq!(grouped(1_234_567.0), "1,234,567");
        assert_eq!(grouped(-5.0), "0");
    }

    #[test]
    fn compact_healing_summary_totals_and_rates_follow_the_value_color() {
        let board = Board::sample();
        let mut cfg = Config::default().widgets.meter;
        cfg.common.background = "#6EE7B7".into();
        cfg.columns = Columns {
            damage: false,
            dps: false,
            hps: true,
            share: false,
        };
        let total = grouped(board.total_healing());
        let healer = grouped(
            board
                .rows()
                .iter()
                .map(|row| row.healing)
                .fold(0.0, f64::max),
        );
        for (color, expected) in [("#000000", Rgba::rgb(0, 0, 0)), ("", HEALING_TEXT)] {
            cfg.value.color = color.into();
            let picture = fitted_meter(&board, &cfg, 1.0, Some(96), &mut Fixed);
            for label in [total.as_str(), healer.as_str(), "HPS "] {
                assert!(picture.ops.iter().any(|op| {
                    matches!(op, Op::Text { text, color, .. } if text.starts_with(label) && *color == expected)
                }), "{label} should use {expected:?}");
            }
        }
    }

    #[test]
    fn compact_docks_keep_both_rates_and_the_chart_inside_the_margin() {
        use crate::{
            config::{Dock, Position, WidgetId},
            placement::{self, Drag, Space},
        };
        let board = Board::sample();
        let mut widgets = Config::default().widgets;
        widgets.meter.columns.hps = true;
        widgets.curve.dual_axis = true;
        let inside = Position::inside(0.02, 0.45);
        let normal = meter(&board, &widgets.meter, 0.827, &mut Fixed);
        for width in [96, 110, 171] {
            let frame = rect(55, 88, 1335, 844);
            let client = rect(55, 116, 1335, 844);
            let space = Space {
                frame,
                work: rect(0, 75, frame.right + 6 + width, 949),
            };
            let mut drag = Drag::new(WidgetId::Meter, inside, (79, 444), (20, 10));
            let pos = drag
                .move_to((1355, 420), (normal.width, normal.height), client, frame)
                .unwrap();
            assert_eq!(pos.dock, Dock::Right);
            let limit = space.compact_widths(pos.dock, normal.width)[1];
            assert_eq!(limit, Some(width));
            let scale = (width as f32 / 200.0).clamp(0.68, 0.827);
            let mut table = fitted_meter(&board, &widgets.meter, scale, limit, &mut Fixed);
            let mut chart = curve(&board, &widgets.curve, scale, limit, &mut Fixed);
            let status = status("Live", &widgets.status, scale, None, None, &mut Fixed);
            decorate(
                &mut table,
                "Damage and healing statistics",
                scale,
                true,
                &mut Fixed,
            );
            decorate(&mut chart, "Chart", scale, true, &mut Fixed);
            let labels = texts(&table);
            for rate in ["DPS ", "HPS "] {
                assert!(labels.iter().any(|cell| cell.starts_with(rate)));
            }
            assert!(lines(&chart).len() >= 2);
            for picture in [&table, &chart] {
                assert_eq!(picture.width, width);
                for op in &picture.ops {
                    match op {
                        Op::Text { rect, .. } | Op::Fill(rect, _) => {
                            assert!(
                                rect.left >= 0
                                    && rect.left <= rect.right
                                    && rect.right <= width
                                    && rect.top >= 0
                                    && rect.bottom <= picture.height,
                                "{op:?}"
                            );
                        }
                        Op::Line { points, .. } => {
                            assert!(points.iter().all(|&(x, y)| (0..width).contains(&x)
                                && (0..picture.height).contains(&y)))
                        }
                    }
                }
            }
            let sizes = [&table, &status, &chart].map(|p| (p.width, p.height));
            let items = WidgetId::PLACED
                .into_iter()
                .zip(sizes)
                .map(|(id, size)| (id, pos, size.into()));
            let at = placement::targets(client, Some(space), items);
            let mut bottom = space.work.top;
            for (point, (_, height)) in at.into_iter().zip(sizes) {
                let (x, y) = point.unwrap().at;
                assert_eq!(x, 1341);
                assert!(y >= bottom && y + height <= space.work.bottom);
                bottom = y + height + 6;
            }
            let mut back = Drag::new(WidgetId::Meter, pos, at[0].unwrap().at, (20, 10));
            let released = back.move_to((680, 370), sizes[0], client, frame).unwrap();
            assert_eq!(released.dock, Dock::Inside);
            assert_eq!(space.compact_widths(released.dock, normal.width)[1], None);
        }
    }

    #[test]
    fn the_meter_shows_the_chosen_columns_for_at_most_max_rows() {
        let board = Board::sample();
        let mut meter = Config::default().widgets.meter;
        meter.max_rows = 2;
        meter.value.color = "#000000".into();
        meter.title.color = "#000000".into();
        meter.columns = Columns {
            damage: false,
            dps: false,
            hps: true,
            share: true,
        };
        let picture = super::meter(&board, &meter, 1.0, &mut Fixed);
        let shown = texts(&picture);
        // Title, summary, three headers (Healing, HPS, Share), then name + 3 cells for 2 healers.
        assert_eq!(shown.len(), 2 + 3 + 2 * 4);
        assert_eq!(&shown[2..5], [text::healing(), "HPS", text::share()]);
        let rate = per_second(
            board
                .rows()
                .iter()
                .find(|row| row.key == "char_128_plosis")
                .unwrap()
                .hps,
        );
        assert!(picture.ops.iter().any(|op| {
            matches!(op, Op::Text { text, color, .. } if *text == rate && *color == Rgba::rgb(0, 0, 0))
        }));
        // In HPS-only mode, the top healer (plosis) is ranked first ahead of skadi2.
        assert_eq!(shown[5], text::operator("char_128_plosis"));
        assert_eq!(shown[9], text::operator("char_1012_skadi2"));
        // Bars grow with healing: the first healer's is the longest.
        let bars: Vec<i32> = picture
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Fill(rect, color) if *color == HEALING_BAR => Some(rect.right - rect.left),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 2);
        assert!(bars[0] > bars[1]);
    }

    #[test]
    fn docked_estimate_labels_fit_even_with_both_axes_and_no_status_widget() {
        use crate::{
            capture::fixture::{event, observe},
            protocol::{Event, Phase},
        };
        let mut widgets = Config::default().widgets;
        widgets.status.common.enabled = false;
        widgets.meter.columns.hps = true;
        widgets.curve.dual_axis = true;
        let mut board = Board::new(None);
        let now = std::time::Instant::now();
        for seq in 1..=5 {
            let frame = Event {
                estimated: true,
                ..event(seq, 1, Phase::Capturing)
            };
            observe(&mut board, frame, seq as f64, 100.0 * seq as f64, now);
        }
        for width in [96, 110, 171] {
            let table = fitted_meter(&board, &widgets.meter, 0.68, Some(width), &mut Fixed);
            let chart = curve(&board, &widgets.curve, 0.68, Some(width), &mut Fixed);
            for picture in [&table, &chart] {
                assert_eq!(picture.width, width);
                let badge = picture
                    .ops
                    .iter()
                    .find_map(|op| match op {
                        Op::Text {
                            rect, text, font, ..
                        } if text.contains(text::estimated()) => Some((rect, text, font)),
                        _ => None,
                    })
                    .expect("the estimate must remain visible without the status widget");
                let (rect, label, font) = badge;
                assert!(
                    rect.left >= 0
                        && rect.right <= width
                        && Fixed.width(label, font) <= rect.right - rect.left
                );
                assert!(
                    font.px >= 8,
                    "estimate squeezed into {} px at dock width {width}",
                    font.px
                );
            }
        }
    }

    #[test]
    fn the_meter_counts_only_this_players_copies() {
        use crate::{
            capture::fixture::{KEY, event, frame},
            protocol::Phase,
        };
        let name = |seats: &[u32]| {
            let mut row = frame(event(1, 1, Phase::Capturing), 2.0, 120.0);
            row["local_seat"] = 1.into();
            let tile = row["board"]["units"][0].clone();
            row["board"]["units"] = seats
                .iter()
                .map(|&seat| {
                    let mut tile = tile.clone();
                    tile["key"] = KEY.into();
                    tile["player_index"] = seat.into();
                    tile
                })
                .collect();
            let mut board = Board::new(None);
            board.observe(
                serde_json::from_value(row).unwrap(),
                std::time::Instant::now(),
            );
            let picture = meter(&board, &Config::default().widgets.meter, 1.0, &mut Fixed);
            texts(&picture)
                .into_iter()
                .find(|text| text.starts_with(text::operator(KEY)))
                .unwrap()
                .to_owned()
        };
        assert!(!name(&[1, 2]).contains('×'));
        assert!(name(&[1, 1, 2]).ends_with(" ×2"));
    }

    #[test]
    fn each_numeric_widget_labels_estimates_without_relying_on_the_status_widget() {
        use crate::{
            capture::fixture::{event, observe},
            protocol::{Event, Phase},
        };
        use std::time::Instant;
        let mut widgets = Config::default().widgets;
        widgets.status.common.enabled = false;
        let now = Instant::now();
        let mut board = Board::new(None);
        for (n, estimated) in [(1, true), (2, false)] {
            let frame = Event {
                estimated,
                ..event(n, n, Phase::Capturing)
            };
            observe(&mut board, frame, 1.0, 15.0, now);
            let meters = meter(&board, &widgets.meter, 1.0, &mut Fixed);
            let chart = curve(&board, &widgets.curve, 1.0, None, &mut Fixed);
            let label = head(&board.rows()[0], &widgets.heads, 1.0, 2, &mut Fixed).unwrap();
            for picture in [&meters, &chart, &label] {
                assert_eq!(
                    texts(picture).iter().any(|t| t.contains(text::estimated())),
                    estimated
                );
            }
        }
    }

    #[test]
    fn file_first_gaps_break_meter_rates_and_curves_before_the_status_arrives() {
        use crate::{
            capture::fixture::{event, observe},
            protocol::{Event, Phase},
        };
        use std::time::Instant;

        let now = Instant::now();
        let live = |seq| Event {
            estimated: true,
            ..event(seq, 1, Phase::Capturing)
        };
        let mut board = Board::new(None);
        observe(&mut board, live(1), 9.0, 80.0, now);
        observe(&mut board, live(2), 10.0, 100.0, now);
        assert_eq!(board.rows()[0].dps, Some(20.0));

        observe(&mut board, live(4), 11.0, 300.0, now);
        let row = &board.rows()[0];
        assert_eq!(row.damage, 300.0);
        assert_eq!((row.dps, row.hps), (None, None));
        let mut cfg = Config::default().widgets.curve;
        for metric in [Metric::Dps, Metric::Hps, Metric::Damage] {
            cfg.metric = metric;
            assert!(lines(&curve(&board, &cfg, 1.0, None, &mut Fixed)).is_empty());
        }

        board.follow(event(3, 0, Phase::Spectating), now);
        board.follow(live(4), now);
        observe(&mut board, live(5), 12.0, 340.0, now);
        let row = &board.rows()[0];
        assert_eq!((row.dps, row.hps), (Some(40.0), Some(10.0)));
    }

    #[test]
    fn simultaneous_meter_uses_shared_peak_and_marks_damage_share() {
        let board = Board::sample();
        let mut meter = Config::default().widgets.meter;
        meter.columns = Columns {
            damage: true,
            dps: true,
            hps: true,
            share: true,
        };
        let picture = super::meter(&board, &meter, 1.0, &mut Fixed);
        let shown = texts(&picture);
        assert!(shown.contains(&text::damage_share()));
        let heal_accents: Vec<i32> = picture
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Fill(rect, color)
                    if color.r == HEALING_ACCENT.r && color.g == HEALING_ACCENT.g =>
                {
                    Some(rect.right - rect.left)
                }
                _ => None,
            })
            .collect();
        assert_eq!(heal_accents.len(), 2);
    }

    #[test]
    fn an_empty_meter_shows_only_its_title() {
        let meter = Config::default().widgets.meter;
        let picture = super::meter(&Board::new(None), &meter, 1.0, &mut Fixed);
        assert_eq!(texts(&picture), [text::damage()]);
        assert_eq!(picture.height, 10 + 23 + 10);
    }

    #[test]
    fn sizes_and_fonts_follow_the_scale() {
        let board = Board::sample();
        let meter = Config::default().widgets.meter;
        let small = super::meter(&board, &meter, 1.0, &mut Fixed);
        let large = super::meter(&board, &meter, 2.0, &mut Fixed);
        assert!((large.width - 2 * small.width).abs() <= 6);
        assert!((large.height - 2 * small.height).abs() <= 6);
        let font = |picture: &Picture| match &picture
            .ops
            .iter()
            .find(|op| matches!(op, Op::Text { .. }))
        {
            Some(Op::Text { font, .. }) => font.clone(),
            _ => unreachable!(),
        };
        assert_eq!((font(&small).px, font(&large).px), (15, 30));
        assert_eq!(font(&small).face, text::font_face());
    }

    #[test]
    fn narrow_charts_keep_the_time_limit_without_overlapping_the_title() {
        let board = Board::sample();
        let mut cfg = Config::default().widgets.curve;
        cfg.window_seconds = 60;
        cfg.dual_axis = true;
        for width in [96, 110, 144, 145, 171] {
            let picture = curve(
                &board,
                &cfg,
                (width as f32 / 200.).max(0.68),
                Some(width),
                &mut Fixed,
            );
            let bounds = |label: &str| {
                picture
                    .ops
                    .iter()
                    .find_map(|op| match op {
                        Op::Text {
                            text,
                            rect,
                            font,
                            align,
                            ..
                        } if text == label => {
                            let length = Fixed.width(text, font);
                            assert!(length <= rect.right - rect.left);
                            let x = if *align == Align::Right {
                                rect.right - length
                            } else {
                                rect.left
                            };
                            Some((x, x + length, rect.top, rect.bottom))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {label} at {width}"))
            };
            let limit = bounds(&text::seconds(60));
            let title = bounds(text::dual_axis());
            assert!(title.1 <= limit.0 || title.3 <= limit.2);
        }
    }

    #[test]
    fn the_curve_spans_its_window_and_draws_every_contributor() {
        let board = Board::sample();
        let mut curve = Config::default().widgets.curve;
        curve.window_seconds = 30;
        curve.dps.palette.truncate(3);
        let picture = super::curve(&board, &curve, 1.0, None, &mut Fixed);
        let drawn = lines(&picture);
        // Four contributors even with just three configured colors.
        assert_eq!(drawn.len(), 4);
        let grid_rect = picture
            .ops
            .iter()
            .find_map(|op| match op {
                Op::Fill(rect, _) if rect.right - rect.left == 360 => Some(*rect),
                _ => None,
            })
            .unwrap();
        for points in &drawn {
            assert_eq!(points.first().unwrap().0, grid_rect.left);
            assert_eq!(points.last().unwrap().0, grid_rect.right - 1);
            assert!(points.iter().all(|&(x, _)| x >= grid_rect.left));
        }
        let labels = texts(&picture);
        assert!(labels.contains(&text::seconds(curve.window_seconds).as_str()));
        let rows = board.rows();
        assert!(labels.contains(&text::operator(&rows[0].key)));
        assert!(labels.contains(&text::operator(&rows[3].key)));
        assert!(!labels.contains(&text::operator(&rows[4].key)));
    }

    #[test]
    fn both_axes_keep_session_colors_in_id_order_across_rank_and_roster_changes() {
        use crate::{capture::fixture::event, protocol::Phase};
        let mut board = Board::new(None);
        let mut cfg = Config::default().widgets.curve;
        cfg.dual_axis = true;
        let sample = |seconds: f64, flipped: bool, count: usize| {
            let totals = |size| {
                (0..size)
                    .map(|i| {
                        let amount = if flipped { 50 + i } else { 20 - i };
                        (format!("char_{i:02}"), amount as f64 * seconds)
                    })
                    .collect()
            };
            Sample {
                seconds,
                damage: totals(count),
                healing: totals(4),
                ..Default::default()
            }
        };
        board.push(sample(0.0, false, 10));
        board.push(sample(1.0, false, 10));
        board.push(sample(2.0, false, 10));
        let slots = |board: &Board| {
            let chart = curve(board, &cfg, 1.0, None, &mut Fixed);
            let colors: Vec<_> = chart
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Line { color, .. } => Some(*color),
                    _ => None,
                })
                .collect();
            let legend: Vec<_> = chart
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Text {
                        text, font, rect, ..
                    } if text.starts_with("char_") => {
                        assert!(font.px < cfg.axis.size as i32);
                        assert!(rect.bottom <= chart.height);
                        Some(text.clone())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(colors.len(), legend.len());
            // Each line has a matching legend sample, including a split stroke for HPS.
            for color in &colors {
                assert!(
                    chart
                        .ops
                        .iter()
                        .any(|op| matches!(op, Op::Fill(_, c) if c == color))
                );
            }
            for (i, color) in colors.iter().enumerate() {
                assert!(!colors[..i].contains(color));
            }
            legend.into_iter().zip(colors).collect::<Vec<_>>()
        };
        let initial = slots(&board);
        assert_eq!(initial.len(), 14);
        board.push(sample(3.0, true, 10));
        assert_eq!(slots(&board), initial);
        board.push(sample(4.0, true, 11));
        board.push(sample(5.0, true, 11));
        board.push(sample(6.0, true, 11));
        let extended = slots(&board);
        assert_eq!(&extended[..14], &initial);
        assert_eq!(extended[14].0, text::operator("char_10"));
        let now = std::time::Instant::now();
        board.follow(event(1, 2, Phase::Capturing), now);
        board.push(Sample {
            seconds: 1.0,
            damage: [("char_10".into(), 1.0)].into(),
            ..Default::default()
        });
        let (_, entries, _, _) = series_for(&board, &cfg);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].color, extended[14].1);

        // A smaller ID joins ahead of a returning operator and does not
        // displace either of its two colors, even after a whole wave away.
        board.follow(event(2, 3, Phase::Capturing), now);
        for seconds in [0.0, 1.0] {
            board.push(Sample {
                seconds,
                damage: [
                    ("char_01".into(), 100.0 * seconds),
                    ("char_000".into(), seconds),
                ]
                .into(),
                healing: [("char_01".into(), seconds)].into(),
                ..Default::default()
            });
        }
        let (_, entries, _, _) = series_for(&board, &cfg);
        assert_eq!(
            entries.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(),
            ["char_000", "char_01", "char_01"]
        );
        assert_eq!(entries[1].color, initial[2].1);
        assert_eq!(entries[2].color, initial[3].1);
        assert!(!extended.iter().any(|(_, color)| *color == entries[0].color));
    }

    #[test]
    fn large_rate_labels_leave_a_visible_plot_in_the_smallest_dock() {
        let mut board = Board::new(None);
        for seconds in [1.0, 2.0, 3.0] {
            board.push(Sample {
                seconds,
                damage: [("char_test".into(), 1_000_000.0 * seconds)].into(),
                healing: [("char_test".into(), 500_000.0 * seconds)].into(),
                ..Default::default()
            });
        }
        let mut cfg = Config::default().widgets.curve;
        cfg.dual_axis = true;
        cfg.axis.size = 36.0;
        let chart = super::curve(&board, &cfg, 0.68, Some(96), &mut Fixed);
        assert!(texts(&chart).contains(&"1M"));
        assert!(texts(&chart).contains(&"500k"));
        assert!(chart.ops.iter().all(|op| match op {
            Op::Text { rect, .. } | Op::Fill(rect, _) =>
                rect.left >= 0 && rect.right <= 96 && rect.right >= rect.left,
            Op::Line { points, .. } => points.iter().all(|&(x, _)| (0..96).contains(&x)),
        }));
    }

    #[test]
    fn dense_columns_keep_both_extrema_in_time_order_and_connect_at_the_endpoints() {
        let points = [5, 8, 9, 3, 1, 6, 4]
            .into_iter()
            .map(|y| (0, y))
            .chain([7, 2, 5, 8, 6].into_iter().map(|y| (1, y)))
            .chain([(2, 4)]);
        assert_eq!(
            pixel_line(points),
            [
                (0, 5),
                (0, 9),
                (0, 1),
                (0, 4),
                (1, 7),
                (1, 2),
                (1, 8),
                (1, 6),
                (2, 4),
            ]
        );
        assert_eq!(pixel_line((0..3000).map(|y| (0, y))), [(0, 0), (0, 2999)]);
    }

    #[test]
    fn rate_charts_do_not_connect_across_a_gap_in_observations() {
        let mut board = Board::new(None);
        for seconds in [1.0, 2.0, 3.0, 12.0, 13.0, 14.0] {
            board.push(Sample {
                seconds,
                damage: [("char_test".into(), 100.0 * seconds)].into(),
                healing: [("char_test".into(), 50.0 * seconds)].into(),
                ..Default::default()
            });
        }
        for series in [Series::Total, Series::Operators] {
            let mut cfg = Config::default().widgets.curve;
            cfg.series = series;
            cfg.dual_axis = true;
            let picture = super::curve(&board, &cfg, 1.0, None, &mut Fixed);
            let drawn = lines(&picture);
            assert_eq!(drawn.len(), 4);
            assert!(
                drawn
                    .iter()
                    .all(|points| points.len() == 2 && points[1].0 - points[0].0 < 40)
            );
        }
    }

    #[test]
    fn short_healing_palettes_use_the_remaining_hps_slots_before_generated_colors() {
        let mut board = Board::new(None);
        for seconds in [0.0, 1.0, 2.0] {
            let totals = |rate| {
                (1..=3)
                    .map(|i| (format!("char_{i}"), seconds * rate))
                    .collect()
            };
            board.push(Sample {
                seconds,
                damage: totals(0.0),
                healing: totals(10.0),
                ..Default::default()
            });
        }
        for fields in [
            serde_json::json!({"metric":"hps","enabled":true,"lineWidth":4,"smooth":false,
                "palette":["#010203","#456789"]}),
            serde_json::json!({"metric":"hps","palette":["#123456","#234567","#345678"],
                "hps":{"palette":["#010203","#456789"]}}),
        ] {
            let cfg = Config::from_value(serde_json::json!({"widgets":{"curve":fields}})).unwrap();
            let picture = curve(&board, &cfg.widgets.curve, 1.0, None, &mut Fixed);
            let colors: Vec<_> = picture
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Line { color, .. } => Some(*color),
                    _ => None,
                })
                .collect();
            assert_eq!(
                colors,
                [
                    Rgba::rgb(1, 2, 3),
                    Rgba::rgb(0x45, 0x67, 0x89),
                    Rgba::rgb(0x2D, 0xD4, 0xBF)
                ]
            );
        }
    }

    #[test]
    fn swapping_axes_moves_labels_and_ticks_without_swapping_strokes() {
        let mut board = Board::new(None);
        for seconds in [0.0, 1.0, 2.0, 3.0] {
            board.push(Sample {
                seconds,
                damage: [
                    ("char_hit".into(), seconds * 100.0),
                    ("char_cure".into(), 0.0),
                ]
                .into(),
                healing: [("char_cure".into(), seconds * 20.0)].into(),
                ..Default::default()
            });
        }
        let mut cfg = Config::default().widgets.curve;
        cfg.dual_axis = true;
        cfg.dps.line_width = 4.0;
        cfg.dps.dashed = true;
        cfg.dps.smooth = false;
        cfg.dps.palette[0] = "#AA1122".into();
        cfg.hps.line_width = 1.0;
        cfg.hps.dashed = false;
        cfg.hps.palette[0] = "#11BB33".into();
        for swap in [false, true] {
            cfg.swap_axes = swap;
            for width in [None, Some(144)] {
                for series in [Series::Operators, Series::Total] {
                    cfg.series = series;
                    let chart = curve(&board, &cfg, 1.0, width, &mut Fixed);
                    for (healing, name, tick, expected, dashed, thickness) in [
                        (false, "char_hit", "100", Rgba::rgb(170, 17, 34), true, 4),
                        (true, "char_cure", "20", Rgba::rgb(17, 187, 51), false, 1),
                    ] {
                        let points = chart
                            .ops
                            .iter()
                            .find_map(|op| match op {
                                Op::Line {
                                    color,
                                    width,
                                    dashed: pattern,
                                    points,
                                } if *color == expected => {
                                    assert_eq!((*pattern, *width), (dashed, thickness));
                                    Some(points)
                                }
                                _ => None,
                            })
                            .unwrap();
                        let right = healing != swap;
                        let bounds = |label: &str| {
                            chart
                                .ops
                                .iter()
                                .find_map(|op| match op {
                                    Op::Text { text, rect, .. } if text == label => Some(*rect),
                                    _ => None,
                                })
                                .unwrap()
                        };
                        let tick = bounds(&text::per_second(tick));
                        assert_eq!(tick.left >= points.last().unwrap().0, right);
                        if series == Series::Operators {
                            let label = bounds(text::operator(name));
                            if width.is_some() {
                                assert!(label.top > points[0].1);
                                assert_eq!(label.left >= chart.width / 2, right);
                            } else if right {
                                assert!(label.left > tick.right);
                            } else {
                                assert!(label.right < tick.left);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn dual_preset_labels_the_only_series_by_its_actual_metric() {
        let mut board = Board::new(None);
        for seconds in [1.0, 2.0] {
            board.push(Sample {
                seconds,
                damage: [("char_medic".into(), 0.0)].into(),
                healing: [("char_medic".into(), 100.0 * seconds)].into(),
                ..Default::default()
            });
        }
        let mut cfg = Config::default().widgets.curve;
        cfg.series = Series::Operators;
        cfg.dual_axis = true;
        cfg.metric = Metric::Damage;
        for swap in [false, true] {
            cfg.swap_axes = swap;
            let picture = super::curve(&board, &cfg, 1.0, None, &mut Fixed);
            assert!(texts(&picture).contains(&"HPS"));
            assert!(!texts(&picture).contains(&"DPS"));
            assert!(!texts(&picture).contains(&text::dual_axis()));
            for label in [text::operator("char_medic"), &text::per_second("100")] {
                assert!(
                    picture
                        .ops
                        .iter()
                        .any(|op| matches!(op, Op::Text { text, rect, .. }
                    if text == label && (rect.right < picture.width / 2) == swap))
                );
            }
        }
    }

    #[test]
    fn dual_axis_curve_draws_left_dps_and_right_hps_axes() {
        let board = Board::sample();
        let mut curve = Config::default().widgets.curve;
        curve.dual_axis = true;
        curve.series = Series::Total;
        let picture = super::curve(&board, &curve, 1.0, None, &mut Fixed);
        let drawn = lines(&picture);
        assert_eq!(drawn.len(), 2);
        let labels = texts(&picture);
        assert!(labels.contains(&"DPS"));
        assert!(labels.contains(&"HPS"));
        assert!(labels.contains(&text::dual_axis()));
        for op in &picture.ops {
            if let Op::Text { rect, text, .. } = op {
                match text.as_str() {
                    "DPS" => assert!(rect.right <= drawn[0][0].0),
                    "HPS" => assert!(rect.left > drawn[0].last().unwrap().0),
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn a_short_round_fills_the_curve_from_the_left() {
        let mut curve = Config::default().widgets.curve;
        curve.series = Series::Total;
        curve.metric = Metric::Damage;
        curve.dual_axis = false;
        curve.dps.palette[0] = "#FF0000".into();
        let board = Board::sample();
        let picture = super::curve(&board, &curve, 1.0, None, &mut Fixed);
        let drawn = lines(&picture);
        assert_eq!(drawn.len(), 1);
        let grid_rect = picture
            .ops
            .iter()
            .find_map(|op| match op {
                Op::Fill(rect, _) if rect.right - rect.left == 360 => Some(*rect),
                _ => None,
            })
            .unwrap();
        assert_eq!(drawn[0].first().unwrap().0, grid_rect.left);
        assert_eq!(drawn[0].last().unwrap().0, grid_rect.right - 1);
        assert!(
            picture.ops.iter().any(|op| {
                matches!(op, Op::Line { color, .. } if *color == Rgba::rgb(255, 0, 0))
            })
        );
        // Cumulative damage only rises, so y (downwards) never grows.
        assert!(drawn[0].windows(2).all(|pair| pair[1].1 <= pair[0].1));
        assert!(texts(&picture).contains(&text::total()));
    }

    #[test]
    fn smooth_lines_ease_a_jump_without_overshoot_and_end_at_the_latest_rate() {
        let mut board = Board::new(None);
        for tick in 0..=1200 {
            let seconds = f64::from(tick) / 20.0;
            // 100 per second and one hit of 5000 at 30 s: the 5-second rate jumps by 1000.
            let damage = 100.0 * seconds + if seconds >= 30.0 { 5000.0 } else { 0.0 };
            board.push(Sample {
                seconds,
                damage: [("char_test".into(), damage)].into(),
                ..Default::default()
            });
        }
        let mut cfg = Config::default().widgets.curve;
        cfg.series = Series::Total;
        let mut draw = |smooth| {
            cfg.dps.smooth = smooth;
            let picture = super::curve(&board, &cfg, 1.0, None, &mut Fixed);
            let drawn = lines(&picture);
            assert_eq!(drawn.len(), 1);
            drawn[0].clone()
        };
        let (straight, smooth) = (draw(false), draw(true));
        let steepest = |line: &[(i32, i32)]| {
            line.windows(2)
                .map(|pair| (pair[1].1 - pair[0].1).abs())
                .max()
                .unwrap()
        };
        // About 80 pixels between two samples, eased over about a second of game time.
        assert!(steepest(&straight) > 70);
        assert!(steepest(&smooth) < 30);
        assert!(smooth.windows(2).all(|pair| pair[1].0 - pair[0].0 <= 1));
        let span = |line: &[(i32, i32)]| {
            let ys = line.iter().map(|&(_, y)| y);
            (ys.clone().min().unwrap(), ys.max().unwrap())
        };
        let (top, bottom) = span(&straight);
        let (smooth_top, smooth_bottom) = span(&smooth);
        assert!(smooth_top >= top && smooth_bottom <= bottom);
        assert_eq!(smooth.first(), straight.first());
        assert_eq!(smooth.last(), straight.last());
    }

    #[test]
    fn explicit_text_color_wins_over_the_healing_accent() {
        let board = Board::sample();
        let mut heads = Config::default().widgets.heads;
        heads.text.color = "#000000".into();
        heads.fields = Columns {
            damage: false,
            dps: false,
            hps: true,
            share: false,
        };
        let row = board
            .rows()
            .into_iter()
            .find(|r| r.hps.is_some_and(|v| v > 0.))
            .unwrap();
        let rate = per_second(row.hps);
        let head = super::head(&row, &heads, 1.0, 1, &mut Fixed).unwrap();
        assert!(head.ops.iter().any(|op| {
            matches!(op, Op::Text { text, color, .. } if *text == rate && *color == Rgba::rgb(0, 0, 0))
        }));
    }

    #[test]
    fn healing_curves_leave_out_operators_who_never_healed() {
        let mut curve = Config::default().widgets.curve;
        curve.metric = Metric::Hps;
        let picture = super::curve(&Board::sample(), &curve, 1.0, None, &mut Fixed);
        assert_eq!(lines(&picture).len(), 2);
    }

    #[test]
    fn nice_ceilings_are_one_two_or_five_times_a_power_of_ten() {
        assert_eq!(nice(0.0), 1.0);
        assert_eq!(nice(f64::NAN), 1.0);
        assert_eq!(nice(7.0), 10.0);
        assert_eq!(nice(10.0), 10.0);
        assert_eq!(nice(1234.0), 2000.0);
        assert_eq!(nice(4100.0), 5000.0);
    }

    #[test]
    fn edit_mode_widens_a_widget_to_fit_its_name() {
        let status = Config::default().widgets.status;
        let mut picture = super::status("ok", &status, 1.0, None, None, &mut Fixed);
        let narrow = picture.width;
        decorate(&mut picture, "A long widget name", 1.0, false, &mut Fixed);
        assert!(picture.width > narrow);
        assert_eq!(texts(&picture).last(), Some(&"A long widget name"));
    }

    #[test]
    fn head_labels_show_the_chosen_figures_one_per_line_with_numbers_aligned() {
        let mut heads = Config::default().widgets.heads;
        let row = capture::Row {
            estimated: false,
            key: "char_test".into(),
            card_uid: None,
            instance_index: None,
            damage: 12_345.4,
            share: 0.254,
            average_dps: Some(1_000.0),
            dps: Some(1_234.0),
            healing: 6_000.0,
            healing_share: 0.5,
            average_hps: Some(500.0),
            hps: None,
            physical: 12_345.4,
            arts: 0.0,
            true_damage: 0.0,
            elemental: 0.0,
        };
        heads.fields = Columns {
            damage: true,
            dps: true,
            hps: true,
            share: true,
        };
        let picture = head(&row, &heads, 1.0, 2, &mut Fixed).unwrap();
        let shown = texts(&picture);
        assert_eq!(
            shown,
            [
                text::copies_badge(2).as_str(),
                text::damage(),
                "12,345",
                "DPS",
                text::per_second("1,234").as_str(),
                "HPS",
                "-",
                text::damage_share(),
                "25.4%"
            ]
        );
        // Hybrid operator gets both damage and healing accent bars on the top edge.
        let accents: Vec<Rgba> = picture
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Fill(rect, color) if rect.top == 0 => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(accents, [HEAD_DAMAGE, HPS_ACCENT]);

        heads.fields = Columns {
            damage: false,
            dps: false,
            hps: true,
            share: true,
        };
        let hps_only = head(&row, &heads, 1.0, 1, &mut Fixed).unwrap();
        assert_eq!(
            texts(&hps_only),
            [text::healing(), "6,000", "HPS", "-", text::share(), "50.0%"]
        );

        heads.fields = Columns {
            damage: false,
            dps: false,
            hps: false,
            share: false,
        };
        assert!(head(&row, &heads, 1.0, 1, &mut Fixed).is_none());
    }
}
