//! What each widget shows: a picture made of drawing operations in pixels, built from the board
//! and the configuration. Pure, so it builds and is tested on any host; `paint` draws it.
use crate::{
    capture::{self, Board, Sample, Totals},
    config::{Columns, Curve, Heads, Meter, Metric, Rgba, Series, Status, TextStyle},
    text,
};
use std::collections::VecDeque;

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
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

/// A column of a list: its header, the widest value it is sized for, and one cell per row.
struct Column {
    header: String,
    template: String,
    cells: Vec<String>,
}

/// The operators of the round, highest damage first.
pub fn meter(board: &Board, cfg: &Meter, scale: f32, measure: &mut impl Measure) -> Picture {
    let rows: Vec<_> = board
        .rows()
        .into_iter()
        .take(cfg.max_rows as usize)
        .collect();
    let Columns {
        damage,
        dps,
        hps,
        share,
    } = cfg.columns;
    let mut columns = Vec::new();
    // Columns fit 12,345,678 damage and 99,999 per second, and widen for larger values.
    if damage {
        columns.push(Column {
            header: text::damage().into(),
            template: grouped(12_345_678.0),
            cells: rows.iter().map(|row| grouped(row.damage)).collect(),
        });
    }
    let rates = |header: &str, rate: fn(&capture::Row) -> Option<f64>| Column {
        header: header.into(),
        template: per_second(Some(99_999.0)),
        cells: rows.iter().map(|row| per_second(rate(row))).collect(),
    };
    if dps {
        columns.push(rates("DPS", |row| row.dps));
    }
    if hps {
        columns.push(rates("HPS", |row| row.hps));
    }
    if share {
        columns.push(Column {
            header: text::share().into(),
            template: "100.0%".into(),
            cells: rows
                .iter()
                .map(|row| format!("{:.1}%", row.share * 100.0))
                .collect(),
        });
    }
    let heading = board
        .seconds()
        .map_or_else(|| text::damage().into(), text::damage_after);
    let names = rows.iter().map(|row| text::operator(&row.key).to_owned());
    let shares = rows.iter().map(|row| row.share);
    list(
        &text::qualify(&heading, board.estimated()),
        names.zip(shares).collect(),
        columns,
        [&cfg.title, &cfg.name, &cfg.value],
        Rgba::or(&cfg.bar_color, Rgba::rgb(38, 72, 110)),
        scale,
        measure,
    )
}

/// A titled table: each row a name, a bar as wide as its share, and right-aligned columns.
fn list(
    heading: &str,
    rows: Vec<(String, f64)>,
    columns: Vec<Column>,
    [title, name, value]: [&TextStyle; 3],
    bar: Rgba,
    scale: f32,
    measure: &mut impl Measure,
) -> Picture {
    let colors = [title, name, value].map(|style| Rgba::or(&style.color, TEXT));
    let [title, name, value] = [title, name, value].map(|style| Font::of(style, scale));
    let header = Font {
        px: (value.px * 3 / 4).max(1),
        bold: true,
        ..value.clone()
    };
    let (pad, inset, gap) = (px(10.0, scale), px(6.0, scale), (value.px * 3 / 4).max(1));
    let title_height = title.line();
    let header_height = if rows.is_empty() || columns.is_empty() {
        0
    } else {
        header.line()
    };
    let row_height = name.line().max(value.line());
    let name_width = rows
        .iter()
        .map(|(text, _)| measure.width(text, &name))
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
    let content = inset + name_width + widths.iter().map(|width| gap + width).sum::<i32>() + inset;
    let width = (2 * pad + content).max(2 * pad + measure.width(heading, &title));
    let body = pad + title_height + header_height;
    let height = if rows.is_empty() {
        pad + title_height + pad
    } else {
        body + row_height * rows.len() as i32 + pad
    };
    let mut picture = Picture::new(width, height);
    let inner = width - 2 * pad;
    let bar_inset = px(2.0, scale);
    for (index, (_, share)) in rows.iter().enumerate() {
        let top = body + row_height * index as i32;
        let length = (f64::from(inner) * share.clamp(0.0, 1.0)).round() as i32;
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
    }
    picture.text(
        rect(pad, pad, width - pad, pad + title_height),
        heading.into(),
        &title,
        colors[0],
        Align::Left,
    );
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
            picture.text(
                rect(left, top, right, top + header_height),
                column.header.clone(),
                &header,
                colors[0],
                Align::Right,
            );
        }
    }
    for (index, (text, _)) in rows.into_iter().enumerate() {
        let top = body + row_height * index as i32;
        let bottom = top + row_height;
        picture.text(
            rect(pad + inset, top, pad + inset + name_width, bottom),
            text,
            &name,
            colors[1],
            Align::Left,
        );
        for (column, &(left, right)) in columns.iter().zip(&column_x) {
            picture.text(
                rect(left, top, right, bottom),
                column.cells[index].clone(),
                &value,
                colors[2],
                Align::Right,
            );
        }
    }
    picture
}

const TEXT: Rgba = Rgba::rgb(236, 238, 240);

/// A label over an operator: the chosen figures of its row, one per line, with the names in
/// one column and the numbers starting together in the next; `None` when no figure is chosen.
pub fn head(
    row: &capture::Row,
    cfg: &Heads,
    scale: f32,
    measure: &mut impl Measure,
) -> Option<Picture> {
    let Columns {
        damage,
        dps,
        hps,
        share,
    } = cfg.fields;
    let rate = |value: Option<f64>| value.map_or_else(|| "-".into(), grouped);
    let lines: Vec<(&str, String)> = [
        damage.then(|| (text::damage(), grouped(row.damage))),
        dps.then(|| ("DPS", rate(row.dps))),
        hps.then(|| ("HPS", rate(row.hps))),
        share.then(|| (text::share(), format!("{:.0}%", row.share * 100.0))),
    ]
    .into_iter()
    .flatten()
    .collect();
    if lines.is_empty() {
        return None;
    }
    let font = Font::of(&cfg.text, scale);
    let (horizontal, vertical, gap) = (px(6.0, scale), px(2.0, scale), px(6.0, scale));
    let (mut names, mut values) = (0, 0);
    for (name, value) in &lines {
        names = names.max(measure.width(name, &font));
        values = values.max(measure.width(value, &font));
    }
    let left = horizontal + names + gap;
    let badge = row.estimated.then(text::estimated);
    let width = (left + values + horizontal)
        .max(badge.map_or(0, |label| 2 * horizontal + measure.width(label, &font)));
    let height = font.line() * (lines.len() as i32 + i32::from(row.estimated)) + 2 * vertical;
    let color = Rgba::or(&cfg.text.color, TEXT);
    let mut picture = Picture::new(width, height);
    let mut top = vertical;
    if let Some(label) = badge {
        let bottom = top + font.line();
        picture.text(
            rect(horizontal, top, width - horizontal, bottom),
            label.into(),
            &font,
            color,
            Align::Left,
        );
        top = bottom;
    }
    for (name, value) in lines {
        let bottom = top + font.line();
        let name_rect = rect(horizontal, top, horizontal + names, bottom);
        picture.text(name_rect, name.into(), &font, color, Align::Left);
        let value_rect = rect(left, top, left + values, bottom);
        picture.text(value_rect, value, &font, color, Align::Left);
        top = bottom;
    }
    Some(picture)
}

/// One line of collector status.
pub fn status(line: &str, cfg: &Status, scale: f32, measure: &mut impl Measure) -> Picture {
    let font = Font::of(&cfg.text, scale);
    let (horizontal, vertical) = (px(8.0, scale), px(4.0, scale));
    // A long error, such as one with a path, is cut rather than stretched across the game.
    let width = measure.width(line, &font).min(60 * font.px) + 2 * horizontal;
    let height = font.line() + 2 * vertical;
    let mut picture = Picture::new(width, height);
    picture.text(
        rect(horizontal, vertical, width - horizontal, height - vertical),
        line.into(),
        &font,
        Rgba::or(&cfg.text.color, TEXT),
        Align::Left,
    );
    picture
}

/// A line over time per series, newest at the right, with a legend.
pub fn curve(board: &Board, cfg: &Curve, scale: f32, measure: &mut impl Measure) -> Picture {
    let (title, axis) = (Font::of(&cfg.title, scale), Font::of(&cfg.axis, scale));
    let axis_color = Rgba::or(&cfg.axis.color, TEXT);
    let (pad, gap) = (px(8.0, scale), px(8.0, scale));
    let (plot_width, plot_height) = (
        px(cfg.width as f32, scale).max(1),
        px(cfg.height as f32, scale).max(1),
    );
    let window = f64::from(cfg.window_seconds);
    let (start, lines) = series(board.samples(), cfg);
    let swatch = (axis.px * 2 / 3).max(1);
    let legend_width = lines
        .iter()
        .map(|(label, _)| measure.width(label, &axis))
        .max()
        .map_or(0, |label| gap + swatch + gap / 2 + label.min(10 * axis.px));
    let title_height = title.line();
    let legend_height = axis.line() * lines.len() as i32;
    let heading = text::qualify(text::metric(cfg.metric), board.estimated());
    let period = text::seconds(cfg.window_seconds);
    let width = 2 * pad
        + (plot_width + legend_width)
            .max(measure.width(&heading, &title) + gap + measure.width(&period, &title));
    let height = pad + title_height + plot_height.max(legend_height) + pad;
    let mut picture = Picture::new(width, height);
    let plot = rect(
        pad,
        pad + title_height,
        pad + plot_width,
        pad + title_height + plot_height,
    );

    let mut grid = axis_color;
    grid.a /= 3;
    for step in 0..=4 {
        let y = plot.top + (plot_height - 1) * step / 4;
        picture
            .ops
            .push(Op::Fill(rect(plot.left, y, plot.right, y + 1), grid));
    }
    let ceiling = nice(
        lines
            .iter()
            .flat_map(|(_, points)| points.iter().map(|&(_, value)| value))
            .fold(0.0, f64::max),
    );
    let palette: Vec<Rgba> = cfg
        .palette
        .iter()
        .map(|color| Rgba::or(color, TEXT))
        .collect();
    let line_width = px(cfg.line_width, scale).max(1);
    for (index, (_, points)) in lines.iter().enumerate() {
        let points: Vec<(i32, i32)> = points
            .iter()
            .map(|&(seconds, value)| {
                let x = ((seconds - start) / window * f64::from(plot_width - 1)).round() as i32;
                let y = (value / ceiling * f64::from(plot_height - 1)).round() as i32;
                (plot.left + x, plot.bottom - 1 - y)
            })
            .collect();
        if points.len() > 1 {
            picture.ops.push(Op::Line {
                points,
                color: palette[index % palette.len()],
                width: line_width,
            });
        }
    }

    let title_color = Rgba::or(&cfg.title.color, TEXT);
    picture.text(
        rect(pad, pad, width - pad, pad + title_height),
        heading.into_owned(),
        &title,
        title_color,
        Align::Left,
    );
    picture.text(
        rect(pad, pad, width - pad, pad + title_height),
        period,
        &title,
        title_color,
        Align::Right,
    );
    let top_label = match cfg.metric {
        Metric::Damage => grouped(ceiling),
        Metric::Dps | Metric::Hps => text::per_second(&grouped(ceiling)),
    };
    picture.text(
        rect(
            plot.left + px(2.0, scale),
            plot.top,
            plot.right,
            plot.top + axis.line(),
        ),
        top_label,
        &axis,
        axis_color,
        Align::Left,
    );
    let legend = plot.right + gap;
    for (index, (label, _)) in lines.into_iter().enumerate() {
        let top = plot.top + axis.line() * index as i32;
        let middle = top + (axis.line() - swatch) / 2;
        picture.ops.push(Op::Fill(
            rect(legend, middle, legend + swatch, middle + swatch),
            palette[index % palette.len()],
        ));
        picture.text(
            rect(
                legend + swatch + gap / 2,
                top,
                width - pad,
                top + axis.line(),
            ),
            label,
            &axis,
            axis_color,
            Align::Left,
        );
    }
    picture
}

fn counters(sample: &Sample, metric: Metric) -> &Totals {
    match metric {
        Metric::Hps => &sample.healing,
        Metric::Dps | Metric::Damage => &sample.damage,
    }
}

/// Each series' label and `(seconds, value)` points.
type Lines = Vec<(String, Vec<(f64, f64)>)>;

/// The game time the plot starts at, and its series. The plot spans `windowSeconds` from the
/// start of the round until the round is longer than that.
fn series(samples: &VecDeque<Sample>, cfg: &Curve) -> (f64, Lines) {
    let (Some(first), Some(last)) = (samples.front(), samples.back()) else {
        return (0.0, Vec::new());
    };
    let start = (last.seconds - f64::from(cfg.window_seconds)).max(first.seconds);
    let metric = cfg.metric;
    let keys: Vec<Option<&String>> = match cfg.series {
        Series::Total => vec![None],
        Series::Operators => {
            let mut keys: Vec<(&String, f64)> = counters(last, metric)
                .iter()
                .filter(|(_, value)| **value > 0.0)
                .map(|(key, value)| (key, *value))
                .collect();
            keys.sort_by(|a, b| b.1.total_cmp(&a.1));
            keys.into_iter()
                .take(cfg.palette.len())
                .map(|(key, _)| Some(key))
                .collect()
        }
    };
    let lines = keys
        .into_iter()
        .map(|key| {
            let value = |sample: &Sample| {
                let totals = counters(sample, metric);
                key.map_or_else(|| totals.values().sum(), |key| capture::total(totals, key))
            };
            let points = samples
                .iter()
                .enumerate()
                .filter(|(_, sample)| sample.seconds >= start)
                .filter_map(|(index, sample)| {
                    let value = match metric {
                        Metric::Damage => Some(value(sample)),
                        Metric::Dps | Metric::Hps => capture::rate(samples, index, value),
                    };
                    value.map(|value| (sample.seconds, value.max(0.0)))
                })
                .collect();
            let label = key.map_or(text::total(), |key| text::operator(key));
            (label.to_owned(), points)
        })
        .collect();
    (start, lines)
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
pub fn decorate(picture: &mut Picture, label: &str, scale: f32, measure: &mut impl Measure) {
    const MARK: Rgba = Rgba::rgb(0, 230, 118);
    let font = Font {
        face: text::font_face().into(),
        px: px(12.0, scale).max(1),
        bold: true,
    };
    let (padding, border) = (px(4.0, scale), px(2.0, scale).max(1));
    let tab_width = measure.width(label, &font) + 2 * padding;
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
    use crate::config::Config;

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
    fn the_meter_shows_the_chosen_columns_for_at_most_max_rows() {
        let board = Board::sample();
        let mut meter = Config::default().widgets.meter;
        meter.max_rows = 2;
        meter.columns = Columns {
            damage: false,
            dps: false,
            hps: true,
            share: true,
        };
        let picture = super::meter(&board, &meter, 1.0, &mut Fixed);
        let shown = texts(&picture);
        let rows = board.rows();
        // Title, two headers, then name, HPS and share for each of the two rows.
        assert_eq!(shown.len(), 1 + 2 + 2 * 3);
        assert_eq!(&shown[1..3], ["HPS", "Share"]);
        assert_eq!(shown[3], text::operator(&rows[0].key));
        assert_eq!(shown[5], format!("{:.1}%", rows[0].share * 100.0));
        assert_eq!(shown[6], text::operator(&rows[1].key));
        // Bars grow with the share: the first row's is the longest.
        let bars: Vec<i32> = picture
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Fill(rect, _) => Some(rect.right - rect.left),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 2);
        assert!(bars[0] > bars[1]);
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
            let chart = curve(&board, &widgets.curve, 1.0, &mut Fixed);
            let label = head(&board.rows()[0], &widgets.heads, 1.0, &mut Fixed).unwrap();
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
            assert!(lines(&curve(&board, &cfg, 1.0, &mut Fixed)).is_empty());
        }

        board.follow(event(3, 0, Phase::Spectating), now);
        board.follow(live(4), now);
        observe(&mut board, live(5), 12.0, 340.0, now);
        let row = &board.rows()[0];
        assert_eq!((row.dps, row.hps), (Some(40.0), Some(10.0)));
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
        assert!((large.width - 2 * small.width).abs() <= 4);
        assert!((large.height - 2 * small.height).abs() <= 4);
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
    fn the_curve_spans_its_window_and_draws_the_top_operators() {
        let board = Board::sample();
        let mut curve = Config::default().widgets.curve;
        curve.window_seconds = 30;
        curve.palette.truncate(3);
        let picture = super::curve(&board, &curve, 1.0, &mut Fixed);
        let drawn = lines(&picture);
        // Three series, newest point at the right edge of the 360-pixel plot.
        assert_eq!(drawn.len(), 3);
        let plot_left = 8;
        for points in &drawn {
            assert_eq!(points.last().unwrap().0, plot_left + 359);
            assert!(points.iter().all(|&(x, _)| x >= plot_left));
            assert!(
                points
                    .iter()
                    .all(|&(_, y)| (8 + 21..8 + 21 + 160).contains(&y))
            );
        }
        let labels = texts(&picture);
        let rows = board.rows();
        assert!(labels.contains(&text::operator(&rows[0].key)));
        assert!(!labels.contains(&text::operator(&rows[3].key)));
    }

    #[test]
    fn a_short_round_fills_the_curve_from_the_left() {
        let mut curve = Config::default().widgets.curve;
        curve.series = Series::Total;
        curve.metric = Metric::Damage;
        let board = Board::sample();
        let picture = super::curve(&board, &curve, 1.0, &mut Fixed);
        let drawn = lines(&picture);
        assert_eq!(drawn.len(), 1);
        // The sample round lasts 60 s, the default window: it starts at the left edge.
        assert_eq!(drawn[0].first().unwrap().0, 8);
        assert_eq!(drawn[0].last().unwrap().0, 8 + 359);
        // Cumulative damage only rises, so y (downwards) never grows.
        assert!(drawn[0].windows(2).all(|pair| pair[1].1 <= pair[0].1));
        assert!(texts(&picture).contains(&text::total()));
    }

    #[test]
    fn healing_curves_leave_out_operators_who_never_healed() {
        let mut curve = Config::default().widgets.curve;
        curve.metric = Metric::Hps;
        let picture = super::curve(&Board::sample(), &curve, 1.0, &mut Fixed);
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
        let mut picture = super::status("ok", &status, 1.0, &mut Fixed);
        let narrow = picture.width;
        decorate(&mut picture, "A long widget name", 1.0, &mut Fixed);
        assert!(picture.width > narrow);
        assert_eq!(texts(&picture).last(), Some(&"A long widget name"));
    }

    #[test]
    fn head_labels_show_the_chosen_figures_one_per_line_with_numbers_aligned() {
        let mut heads = Config::default().widgets.heads;
        let row = capture::Row {
            key: "char_test".into(),
            estimated: false,
            damage: 12_345.4,
            share: 0.254,
            dps: Some(1_234.0),
            hps: None,
        };
        heads.fields = Columns {
            damage: true,
            dps: true,
            hps: true,
            share: true,
        };
        let picture = head(&row, &heads, 1.0, &mut Fixed).unwrap();
        assert_eq!(
            texts(&picture),
            [
                text::damage(),
                "12,345",
                "DPS",
                "1,234",
                "HPS",
                "-",
                text::share(),
                "25%"
            ]
        );
        let starts: Vec<i32> = picture
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Text { rect, .. } => Some(rect.left),
                _ => None,
            })
            .collect();
        // Every number starts at the same place, right of the widest name.
        assert!(starts.chunks(2).all(|pair| pair == [starts[0], starts[1]]));
        assert!(starts[1] > starts[0]);
        heads.fields.hps = false;
        let shorter = head(&row, &heads, 1.0, &mut Fixed).unwrap();
        assert!(shorter.height < picture.height && texts(&shorter).len() == 6);
        heads.fields = Columns {
            damage: false,
            dps: false,
            hps: false,
            share: false,
        };
        assert!(head(&row, &heads, 1.0, &mut Fixed).is_none());
    }
}
