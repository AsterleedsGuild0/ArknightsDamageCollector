//! Screen coordinates, independent of Win32. Only explicit gestures change saved positions.
use crate::{
    config::{Config, Dock, Position, SCALE, WidgetId},
    view::Rect,
};

type Point = (i32, i32);
const GAP: i32 = 6;

pub fn compact_scale(width: i32) -> f32 {
    (width as f32 / 200.0).max(0.68)
}

/// One notch changes the displayed size by 10%. Fitting alone never edits
/// the preference, even if the user scrolls up against an existing cap.
pub fn wheel_scale(saved: f32, delta: i32, base: f32, compact_width: Option<i32>) -> f32 {
    let limit = compact_width.map_or(SCALE.1, |w| (compact_scale(w) / base).min(SCALE.1));
    if delta == 0 || limit <= SCALE.0 || (delta > 0 && saved >= limit) {
        return saved;
    }
    (saved.min(limit) * 1.1_f32.powf(delta as f32 / 120.0)).clamp(SCALE.0, limit)
}

/// The visible game frame includes the title bar. The client area remains the scale reference.
#[derive(Clone, Copy, Debug)]
pub struct Space {
    pub frame: Rect,
    pub work: Rect,
}

impl Space {
    /// Some desktops report a work area spanning several displays. Only use the part
    /// on the game's monitor, and fall back inside if the rectangles disagree.
    pub fn on_monitor(frame: Rect, work: Rect, monitor: Rect) -> Option<Self> {
        let work = Rect {
            left: work.left.max(monitor.left),
            top: work.top.max(monitor.top),
            right: work.right.min(monitor.right),
            bottom: work.bottom.min(monitor.bottom),
        };
        if work.left.max(frame.left) >= work.right.min(frame.right)
            || work.top.max(frame.top) >= work.bottom.min(frame.bottom)
        {
            return None;
        }
        Some(Self { frame, work })
    }

    /// A compact picture belongs to one margin. Its height also depends on
    /// that margin's width, so reusing it on the other side is incorrect.
    pub fn compact_widths(self, preference: Dock, natural: i32) -> [Option<i32>; 2] {
        if preference == Dock::Inside {
            return [None; 2];
        }
        self.widths()
            .map(|width| (96..natural).contains(&width).then_some(width))
    }

    fn widths(self) -> [i32; 2] {
        [
            self.frame.left - self.work.left - GAP,
            self.work.right - self.frame.right - GAP,
        ]
    }

    fn fit(self, item: &Item, used: [i32; 2]) -> Option<(usize, Point, Option<usize>)> {
        let free = self.widths();
        let first = match item.position.dock {
            Dock::Inside => return None,
            Dock::Left => 0,
            Dock::Right => 1,
            Dock::Auto => usize::from(free[1] >= free[0]),
        };
        // Prefer the full picture on either side, then try each fitted picture.
        for compact in [false, true] {
            for side in [first, 1 - first] {
                let size = if compact {
                    let Some(size) = item.sizes.compact[side] else {
                        continue;
                    };
                    size
                } else {
                    item.sizes.natural
                };
                if size.0 <= free[side] && used[side] + size.1 <= self.work.bottom - self.work.top {
                    return Some((side, size, compact.then_some(side)));
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
pub struct Sizes {
    pub natural: Point,
    pub compact: [Option<Point>; 2],
}

impl From<Point> for Sizes {
    fn from(natural: Point) -> Self {
        Self {
            natural,
            compact: [None; 2],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub at: Point,
    pub compact: Option<usize>,
}

struct Item {
    id: WidgetId,
    position: Position,
    sizes: Sizes,
}

pub fn inside(client: Rect, position: Position, size: Point) -> Point {
    (
        span(client.left, client.right, position.x, size.0),
        span(client.top, client.bottom, position.y, size.1),
    )
}

/// Place independent inside widgets as before. Pack each outside column in desired height order.
/// A temporary fallback never overwrites the saved side or either anchor.
pub fn targets(
    client: Rect,
    space: Option<Space>,
    widgets: impl Iterator<Item = (WidgetId, Position, Sizes)>,
) -> [Option<Target>; WidgetId::PLACED.len()] {
    let mut result = [None; WidgetId::PLACED.len()];
    let mut docked = Vec::new();
    for (id, position, sizes) in widgets {
        result[id as usize] = Some(Target {
            at: inside(client, position, sizes.natural),
            compact: None,
        });
        if position.dock != Dock::Inside && space.is_some() {
            docked.push(Item {
                id,
                position,
                sizes,
            });
        }
    }
    let Some(space) = space else { return result };
    let widest = space.widths().into_iter().max().unwrap().max(0);
    docked.sort_by_key(|item| {
        (
            -item.sizes.natural.0.min(widest),
            item.position.dock == Dock::Auto,
        )
    });
    let mut columns: [Vec<_>; 2] = [vec![], vec![]];
    let mut used = [0; 2];
    for item in docked {
        let Some((side, size, compact)) = space.fit(&item, used) else {
            continue;
        };
        let Item { id, position, .. } = item;
        let x = if side == 0 {
            space.frame.left - GAP - size.0
        } else {
            space.frame.right + GAP
        };
        let y = if position.dock_y < 0.0 {
            position.y
        } else {
            position.dock_y
        };
        let top = span(client.top, client.bottom, y, size.1);
        columns[side].push((id, x, top, size.1, compact));
        used[side] += size.1 + GAP;
    }
    for (mut column, mut remaining) in columns.into_iter().zip(used) {
        column.sort_by_key(|&(id, _, top, _, _)| (top, id));
        let mut next = space.work.top;
        for (id, x, top, height, compact) in column {
            // Reserve space below for the rest before clamping this widget.
            let y = top.clamp(next, space.work.bottom - (remaining - GAP));
            result[id as usize] = Some(Target {
                at: (x, y),
                compact,
            });
            next = y + height + GAP;
            remaining -= height + GAP;
        }
    }
    result
}

/// The cursor crosses the actual window edge. Recompute from the press on each move:
/// crossing back and forth during one drag must not destroy the last inside position.
pub struct Drag {
    pub id: WidgetId,
    pub baseline: Position,
    // A form save rebases the report, never the physical start of the gesture.
    original: Position,
    moved: (bool, bool),
    offset: Point,
    press: Point,
    last: Point,
}

impl Drag {
    pub fn new(id: WidgetId, baseline: Position, at: Point, offset: Point) -> Self {
        let press = (at.0 + offset.0, at.1 + offset.1);
        Self {
            id,
            baseline,
            original: baseline,
            moved: (false, false),
            offset,
            press,
            last: press,
        }
    }

    pub fn move_to(
        &mut self,
        cursor: Point,
        sizes: impl Into<Sizes>,
        client: Rect,
        frame: Rect,
    ) -> Option<Position> {
        // Releases and stationary polls must not undo an intervening form save.
        if cursor == self.last {
            return None;
        }
        self.last = cursor;
        self.moved.0 |= cursor.0 != self.press.0;
        self.moved.1 |= cursor.1 != self.press.1;
        let mut position = self.baseline;
        let side = |x| {
            if x < frame.left {
                Dock::Left
            } else if x >= frame.right {
                Dock::Right
            } else {
                Dock::Inside
            }
        };
        let edge = side(cursor.0);
        // Inside always uses the natural picture. Outside, keep the requested
        // anchor: targets() clamps with the size that actually fits the column,
        // which may be on the other side or not yet drawn on a quick release.
        let size = sizes.into().natural;
        let height = if edge == Dock::Inside { size.1 } else { 0 };
        let y = fraction(cursor.1 - self.offset.1, client.top, client.bottom, height);
        if cursor == self.press && self.original.dock != Dock::Inside {
            position.dock = self.original.dock;
            if self.moved.1 {
                position.dock_y = self.original.dock_y;
            }
        } else if edge == Dock::Inside {
            let entering = self.original.dock != Dock::Inside;
            position.dock = Dock::Inside;
            if entering || cursor.0 != self.press.0 {
                position.x = fraction(cursor.0 - self.offset.0, client.left, client.right, size.0);
            } else if self.moved.0 {
                position.x = self.original.x;
            }
            if entering || cursor.1 != self.press.1 {
                position.y = y;
            } else if self.moved.1 {
                position.y = self.original.y;
            }
        } else {
            // A vertical adjustment on the fallback side must retain Auto or the preferred side.
            let same = position.dock != Dock::Inside && side(self.press.0) == edge;
            if !same {
                position.dock = edge;
            }
            if !same || cursor.1 != self.press.1 {
                position.dock_y = y;
            }
        }
        Some(position)
    }

    pub fn changes(&self, config: &Config) -> impl Iterator<Item = (&'static str, f32)> {
        let before = self.baseline;
        let after = config.common(self.id).position;
        [
            ("x", before.x, after.x),
            ("y", before.y, after.y),
            (
                "dock",
                u8::from(before.dock) as f32,
                u8::from(after.dock) as f32,
            ),
            ("dockY", before.dock_y, after.dock_y),
        ]
        .into_iter()
        .filter_map(|(key, before, after)| (before != after).then_some((key, after)))
    }
}

/// The top-left coordinate placing a widget of `size` at `fraction` of `from..to`, kept inside.
fn span(from: i32, to: i32, fraction: f32, size: i32) -> i32 {
    from + (((to - from) as f32 * fraction).round() as i32)
        .min(to - from - size)
        .max(0)
}

/// The fraction of `from..to` that `span` turns into `at`, for a widget of `size` kept inside.
fn fraction(at: i32, from: i32, to: i32, size: i32) -> f32 {
    let length = to - from;
    if length <= 0 {
        return 0.0;
    }
    (at - from).clamp(0, (length - size).max(0)) as f32 / length as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{self, Command};
    const CLIENT: Rect = Rect {
        left: 400,
        top: 100,
        right: 1200,
        bottom: 700,
    };
    const FRAME: Rect = Rect {
        left: 396,
        top: 70,
        right: 1204,
        bottom: 704,
    };

    #[test]
    fn wheel_zoom_follows_the_visible_scale_without_saving_hidden_steps() {
        let mut saved = 1.0;
        for _ in 0..10 {
            saved = wheel_scale(saved, 120, 1.0, Some(150));
        }
        assert_eq!(saved, 1.0);
        let smaller = wheel_scale(saved, -120, 1.0, Some(150));
        assert!((smaller - 0.75 / 1.1).abs() < f32::EPSILON);
        assert_eq!(wheel_scale(0.7, 120, 1.0, Some(150)), 0.75);
        assert_eq!(wheel_scale(1.0, 120, 0.75, Some(171)), 1.1);
        assert_eq!(wheel_scale(1.0, -120, 3.0, Some(96)), 1.0);
        assert_eq!(wheel_scale(saved, 120, 1.0, None), 1.1);
        assert_eq!(wheel_scale(SCALE.1, 120, 1.0, None), SCALE.1);
    }

    #[test]
    fn only_narrow_docks_get_a_temporary_fitted_width() {
        let mut space = Space {
            frame: Rect {
                left: 55,
                top: 88,
                right: 1335,
                bottom: 844,
            },
            work: Rect {
                left: 0,
                top: 75,
                right: 1512,
                bottom: 949,
            },
        };
        assert_eq!(space.compact_widths(Dock::Inside, 363), [None, None]);
        assert_eq!(space.compact_widths(Dock::Right, 61), [None, None]);
        assert_eq!(space.compact_widths(Dock::Right, 363), [None, Some(171)]);
        assert_eq!(space.compact_widths(Dock::Left, 449), [None, Some(171)]);
        space.frame.left += 61;
        space.frame.right += 61;
        assert_eq!(
            space.compact_widths(Dock::Auto, 449),
            [Some(110), Some(110)]
        );
        space.frame.left = 101;
        space.frame.right = 1411;
        assert_eq!(space.compact_widths(Dock::Right, 449), [None, None]);
        space.frame.left = 102;
        assert_eq!(space.compact_widths(Dock::Left, 449), [Some(96), None]);
        space.frame.left = 500;
        assert_eq!(space.compact_widths(Dock::Right, 449), [None, None]);
    }

    #[test]
    fn both_platforms_use_the_same_window_geometry() {
        #[derive(serde::Deserialize)]
        struct Case {
            name: String,
            work: [i32; 4],
            monitor: Option<[i32; 4]>,
            items: Vec<serde_json::Value>,
        }
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../docking-cases.json")).unwrap();
        for case in cases {
            let rect = |[left, top, right, bottom]: [i32; 4]| Rect {
                left,
                top,
                right,
                bottom,
            };
            let work = rect(case.work);
            let space = Space::on_monitor(FRAME, work, case.monitor.map(rect).unwrap_or(work));
            let widgets = WidgetId::PLACED
                .into_iter()
                .zip(&case.items)
                .map(|(id, item)| {
                    let config =
                        Config::from_value(serde_json::json!({"widgets": { (id.key()): item }}))
                            .unwrap();
                    (
                        id,
                        config.common(id).position,
                        serde_json::from_value::<Point>(item["size"].clone())
                            .unwrap()
                            .into(),
                    )
                });
            let result = targets(CLIENT, space, widgets);
            for (got, item) in result.into_iter().zip(&case.items) {
                assert_eq!(
                    serde_json::json!(got.map(|v| v.at)),
                    item["at"],
                    "{}",
                    case.name
                );
            }
        }
    }

    #[test]
    fn dragging_across_a_negative_origin_monitor_keeps_every_outside_panel_on_screen() {
        let work = Rect {
            left: -1920,
            top: -140,
            right: 0,
            bottom: 900,
        };
        for left in (-1920..=-1000).step_by(10) {
            let frame = Rect {
                left,
                top: -130,
                right: left + 1000,
                bottom: 810,
            };
            let space = Some(Space { frame, work });
            for scale in [1, 2, 3] {
                for dock in [Dock::Left, Dock::Right, Dock::Auto] {
                    let position = Position {
                        dock,
                        ..Position::inside(0.1, 0.7)
                    };
                    let sizes = [
                        (280 * scale, 180 * scale),
                        (110 * scale, 40 * scale),
                        (310 * scale, 160 * scale),
                    ];
                    let items = WidgetId::PLACED
                        .into_iter()
                        .zip(sizes)
                        .map(|(id, size)| (id, position, size.into()));
                    let result = targets(frame, space, items);
                    let mut outside = Vec::new();
                    for (point, (width, height)) in result.into_iter().zip(sizes) {
                        let (x, y) = point.unwrap().at;
                        if x >= frame.left && x + width <= frame.right {
                            continue;
                        }
                        assert!(
                            x >= work.left
                                && x + width <= work.right
                                && y >= work.top
                                && y + height <= work.bottom
                        );
                        assert!(x + width + GAP == frame.left || x == frame.right + GAP);
                        for &(l, t, r, b) in &outside {
                            assert!(
                                x + width <= l || x >= r || y + height + GAP <= t || y >= b + GAP
                            );
                        }
                        outside.push((x, y, x + width, y + height));
                    }
                    assert!(!outside.is_empty());
                }
            }
        }
    }

    #[test]
    fn auto_uses_a_second_compact_width_before_returning_inside() {
        let client = Rect {
            left: 130,
            top: 60,
            right: 1154,
            bottom: 636,
        };
        let space = Space {
            frame: client,
            work: Rect {
                left: 0,
                top: 0,
                right: 1366,
                bottom: 728,
            },
        };
        let position = Position {
            dock: Dock::Auto,
            ..Position::inside(0.0, 0.0)
        };
        let widths = space.compact_widths(position.dock, 300);
        assert_eq!(widths, [Some(124), Some(206)]);
        // 12 rows with HPS, a 300px dual-axis chart and the fixed test font.
        let meter = Sizes {
            natural: (314, 263),
            compact: [Some((124, 377)), Some((206, 419))],
        };
        let curve = Sizes {
            natural: (382, 280),
            compact: [Some((124, 312)), Some((206, 346))],
        };
        let items = [
            (WidgetId::Meter, position, meter),
            (WidgetId::Curve, position, curve),
        ];
        let result = targets(client, Some(space), items.into_iter());
        let meter = result[WidgetId::Meter as usize].unwrap();
        let curve = result[WidgetId::Curve as usize].unwrap();
        assert_eq!((meter.at.0, meter.compact), (1160, Some(1)));
        assert_eq!((curve.at.0, curve.compact), (0, Some(0)));
    }

    #[test]
    fn dragging_out_clamps_only_after_fitting_and_survives_reload() {
        let client = Rect {
            left: 146,
            top: 70,
            right: 1426,
            bottom: 790,
        };
        let id = WidgetId::Meter;
        let natural = (257, 137);
        let sizes = Sizes {
            natural,
            compact: [Some((140, 275)), None],
        };
        for intermediate in [false, true] {
            let start = Position::inside(0.01, 0.2);
            let mut drag = Drag::new(id, start, inside(client, start, natural), (20, 10));
            if intermediate {
                drag.move_to((100, 650), natural, client, client);
            }
            let previous = if intermediate { sizes } else { natural.into() };
            let saved = drag.move_to((70, 650), previous, client, client).unwrap();
            let mut config = Config::default();
            config.common_mut(id).position = saved;
            let message = crate::config::layout_message(id, 1, drag.changes(&config)).unwrap();
            let report: serde_json::Value =
                serde_json::from_str(message.strip_prefix("layout ").unwrap()).unwrap();
            let reloaded =
                Config::parse(&serde_json::json!({"widgets": report["layout"]}).to_string())
                    .unwrap();
            let position = reloaded.common(id).position;
            assert_eq!(position.dock, Dock::Left);
            for (right, expected, compact) in [(1920, (1432, 640), None), (1500, (0, 515), Some(0))]
            {
                let space = Space {
                    frame: client,
                    work: Rect {
                        left: 0,
                        top: 0,
                        right,
                        bottom: 1040,
                    },
                };
                let target = targets(client, Some(space), std::iter::once((id, position, sizes)))
                    [id as usize]
                    .unwrap();
                assert_eq!((target.at, target.compact), (expected, compact));
            }
            assert_eq!(position.dock_y, 0.7917);
        }
    }

    #[test]
    fn releasing_a_compact_meter_inside_uses_destination_size_on_the_first_move() {
        let client = Rect {
            left: 110,
            top: 70,
            right: 1390,
            bottom: 790,
        };
        let position = Position {
            dock: Dock::Right,
            ..Position::inside(0.5, 0.2)
        };
        let natural = (257, 137);
        let compact = Sizes {
            natural,
            compact: [None, Some((140, 275))],
        };
        let drop_at = |intermediate: bool| {
            let mut drag = Drag::new(WidgetId::Meter, position, (1396, 150), (20, 10));
            if intermediate {
                drag.move_to((1330, 620), compact, client, client);
            }
            let saved = drag
                .move_to(
                    (1250, 650),
                    if intermediate {
                        natural.into()
                    } else {
                        compact
                    },
                    client,
                    client,
                )
                .unwrap();
            assert_eq!(saved.dock, Dock::Inside);
            inside(client, saved, natural)
        };
        assert_eq!(drop_at(false), drop_at(true));
        assert_eq!(drop_at(false), (1133, 640));
    }

    #[test]
    fn dragging_out_and_back_preserves_the_inside_anchor_until_drop() {
        let id = WidgetId::Meter;
        let mut config = Config::default();
        let start = Position::inside(0.25, 0.2);
        let mut drag = Drag::new(id, start, (600, 220), (20, 10));
        let size = (160, 90);
        assert!(drag.move_to((620, 230), size, CLIENT, FRAME).is_none());
        let inside = drag.move_to((900, 350), size, CLIENT, FRAME).unwrap();
        assert_eq!(inside.dock, Dock::Inside);
        let right = drag.move_to((1220, 350), size, CLIENT, FRAME).unwrap();
        assert_eq!(
            (right.dock, right.dock_y, right.x, right.y),
            (Dock::Right, 0.4, start.x, start.y)
        );
        config.common_mut(id).position = right;
        let message = crate::config::layout_message(id, 5, drag.changes(&config)).unwrap();
        let report: serde_json::Value =
            serde_json::from_str(message.strip_prefix("layout ").unwrap()).unwrap();
        assert_eq!(
            report["layout"]["meter"],
            serde_json::json!({"dock": 2.0, "dockY": 0.4})
        );
        let mut drag = Drag::new(id, right, (1210, 340), (20, 10));
        let left = drag.move_to((390, 350), size, CLIENT, FRAME).unwrap();
        assert_eq!(left.dock, Dock::Left);
        let back = drag.move_to((820, 410), size, CLIENT, FRAME).unwrap();
        assert_eq!((back.dock, back.x, back.y), (Dock::Inside, 0.5, 0.5));
        assert!(drag.move_to((820, 410), size, CLIENT, FRAME).is_none());
    }

    #[test]
    fn a_vertical_drag_on_a_fallback_preserves_the_requested_side() {
        for dock in [Dock::Auto, Dock::Right, Dock::Left] {
            let start = Position {
                dock,
                ..Position::inside(0.2, 0.2)
            };
            let mut drag = Drag::new(WidgetId::Meter, start, (230, 220), (10, 10));
            let updated = drag.move_to((240, 350), (160, 90), CLIENT, FRAME).unwrap();
            assert_eq!(
                updated,
                Position {
                    dock_y: 0.4,
                    ..start
                }
            );
        }
    }

    #[test]
    fn form_revision_during_a_drag_rebases_only_the_edited_fields() {
        let id = WidgetId::Meter;
        let mut config = Config::default();
        let mut drag = Drag::new(id, config.common(id).position, (408, 220), (10, 10));
        let cursor = (1260, 410);
        config.common_mut(id).position = drag.move_to(cursor, (150, 80), CLIENT, FRAME).unwrap();
        let (revision, saved) = drag_update(
            &mut drag,
            &config,
            r#"update {"revision":6,"config":{"widgets":{"meter":{"dock":1,"scale":1.5}}}}"#,
        );
        assert_eq!(saved.common(id).position.dock, Dock::Left);
        assert!(drag.move_to(cursor, (150, 80), CLIENT, FRAME).is_none());
        assert_eq!(
            crate::config::layout_message(id, revision, drag.changes(&saved)).as_deref(),
            Some(r#"layout {"layout":{"meter":{"dockY":0.5}},"revision":6}"#)
        );
    }

    #[test]
    fn a_dragged_position_maps_back_to_the_same_place() {
        let (from, to, size) = (100, 1100, 200);
        for at in [100, 101, 350, 899, 900] {
            assert_eq!(span(from, to, fraction(at, from, to, size), size), at);
        }
        // Dragged past either edge, the widget stays inside.
        assert_eq!(span(from, to, fraction(40, from, to, size), size), 100);
        assert_eq!(span(from, to, fraction(1000, from, to, size), size), 900);
    }

    fn drag_update(drag: &mut Drag, config: &Config, line: &str) -> (u64, Config) {
        let Some(Ok(Command::Update(update))) = options::command(line) else {
            panic!("expected a live form update");
        };
        (
            update.revision,
            update.apply(config, Some((drag.id, &mut drag.baseline))),
        )
    }

    #[test]
    fn releasing_at_the_press_position_after_a_reset_reports_the_move_back() {
        let id = WidgetId::Meter;
        let mut config = Config::parse(r#"{"widgets":{"meter":{"x":0.4,"y":0.3}}}"#).unwrap();
        let mut drag = Drag::new(id, Position::inside(0.4, 0.3), (400, 300), (0, 0));
        let area = Rect {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 1000,
        };
        config.common_mut(id).position = drag.move_to((600, 500), (100, 100), area, area).unwrap();

        let (revision, mut config) = drag_update(
            &mut drag,
            &config,
            r#"update {"revision":2,"config":{"widgets":{"meter":{"x":0.01}}}}"#,
        );
        assert_eq!(
            crate::config::layout_message(id, revision, drag.changes(&config)).as_deref(),
            Some(r#"layout {"layout":{"meter":{"y":0.5}},"revision":2}"#)
        );

        config.common_mut(id).position = drag.move_to((400, 300), (100, 100), area, area).unwrap();
        assert_eq!(
            crate::config::layout_message(id, revision, drag.changes(&config)).as_deref(),
            Some(r#"layout {"layout":{"meter":{"x":0.4}},"revision":2}"#)
        );
    }

    #[test]
    fn scale_and_other_widget_edits_do_not_absorb_an_unsaved_drag() {
        let id = WidgetId::Meter;
        let config = Config::parse(r#"{"widgets":{"meter":{"x":0.6,"y":0.5}}}"#).unwrap();
        let mut drag = Drag::new(id, Position::inside(0.4, 0.3), (400, 300), (0, 0));
        let (revision, config) = drag_update(
            &mut drag,
            &config,
            r#"update {"revision":3,"config":{"widgets":{"meter":{"scale":2},"status":{"y":0.2}}}}"#,
        );
        assert_eq!(
            crate::config::layout_message(id, revision, drag.changes(&config)).as_deref(),
            Some(r#"layout {"layout":{"meter":{"x":0.6,"y":0.5}},"revision":3}"#)
        );
    }
}
