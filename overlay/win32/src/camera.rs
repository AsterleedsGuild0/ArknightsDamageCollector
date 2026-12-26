//! Where an operator stands on screen during a garrison protocol battle.
//!
//! Tile spacing and elevation follow Arknights-Tile-Pos (MIT,
//! https://github.com/yuanyan3060/Arknights-Tile-Pos). The screenshot fits are used
//! only when the camera reader verifies the current placement but has no pose.
use crate::capture::{Placement, UnitTile};
use crate::protocol::CameraPose;
use std::ops::RangeInclusive;

const HIGH_GROUND: f64 = -0.4;
const LEVELS: &str = "activities/act3autochess/";
const MAP: (u32, u32) = (55, 36);

struct View {
    rows: RangeInclusive<u32>,
    cols: RangeInclusive<u32>,
    position: [f32; 3],
}

// A seat can put the same formation in a different part of the map. Shared arenas
// use the panorama camera, which sees both halves regardless of the player's side.
const VIEWS: [View; 4] = [
    View {
        rows: 28..=35,
        cols: 0..=MAP.0 - 1,
        position: [-22.400, -19.175, -9.489],
    },
    View {
        rows: 13..=20,
        cols: 0..=MAP.0 - 1,
        position: [-16.974, -5.555, -12.178],
    },
    View {
        rows: 1..=4,
        cols: 38..=44,
        position: [12.603, 9.705, -9.544],
    },
    View {
        rows: 23..=26,
        cols: 19..=35,
        position: [0.007, -12.532, -12.096],
    },
];

/// Projects the centered, unit-spaced tile model through the sampled Unity camera.
pub struct Camera {
    width: f64,
    height: f64,
    position: [f64; 3],
    axes: [[f64; 3]; 3],
    focal_pixels: f64,
}

/// A tile's center on screen, relative to the client area, and the width of a tile there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
    pub tile: f64,
}

/// The fixed views show this player's board or arena. Other seats' tiles can be anywhere.
fn calibrated(placement: &Placement, local_seat: Option<u32>) -> Option<CameraPose> {
    let local = || {
        placement
            .units
            .iter()
            .filter(|unit| unit.is_local(local_seat))
    };
    local().next()?;
    let view = VIEWS.iter().find(|view| {
        local().all(|unit| view.rows.contains(&unit.row) && view.cols.contains(&unit.col))
    })?;
    Some(CameraPose {
        position: view.position,
        // A -30 degree rotation about the horizontal axis.
        rotation: [-0.258_819, 0.0, 0.0, 0.965_925_9],
        vertical_fov: 40.0,
    })
}

impl Camera {
    /// `latest` is what the camera link holds for this formation. A collector that does not
    /// publish there can send the pose with the placement, whose lifetime it shares.
    pub fn battle(
        placement: &Placement,
        local_seat: Option<u32>,
        latest: Option<Option<CameraPose>>,
        width: i32,
        height: i32,
    ) -> Option<Self> {
        if placement.units.is_empty()
            || (placement.width, placement.height) != MAP
            || height <= 0
            || i64::from(width) * 9 < i64::from(height) * 16
            || !placement
                .level
                .get(..LEVELS.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(LEVELS))
        {
            return None;
        }
        let pose = match latest {
            Some(pose) => pose
                .or(placement.camera)
                .or_else(|| calibrated(placement, local_seat)),
            // An absent publication cannot authorize the fixed view.
            None => placement.camera,
        }?;
        if !pose.valid() {
            return None;
        }
        let [x, y, z, w] = pose.rotation.map(f64::from);
        let s = 2.0 / (x * x + y * y + z * z + w * w);
        let height = f64::from(height);
        Some(Self {
            width: f64::from(width),
            height,
            position: pose.position.map(f64::from),
            // Rotate Unity's local right, up and forward basis into world space.
            axes: [
                [
                    1.0 - s * (y * y + z * z),
                    s * (x * y + w * z),
                    s * (x * z - w * y),
                ],
                [
                    s * (x * y - w * z),
                    1.0 - s * (x * x + z * z),
                    s * (y * z + w * x),
                ],
                [
                    s * (x * z + w * y),
                    s * (y * z - w * x),
                    1.0 - s * (x * x + y * y),
                ],
            ],
            focal_pixels: height / (2.0 * (f64::from(pose.vertical_fov) / 2.0).to_radians().tan()),
        })
    }

    pub fn spot(&self, unit: &UnitTile) -> Option<Spot> {
        let x = f64::from(unit.col) - f64::from(MAP.0 - 1) / 2.0;
        let y = f64::from(MAP.1 - 1) / 2.0 - f64::from(unit.row);
        let z = f64::from(unit.height) * HIGH_GROUND;
        let (center, middle) = self.project(x, y, z)?;
        if !(0.0..self.width).contains(&center) || !(0.0..self.height).contains(&middle) {
            return None;
        }
        let (left, top) = self.project(x - 0.5, y, z)?;
        let (right, bottom) = self.project(x + 0.5, y, z)?;
        Some(Spot {
            x: center,
            y: middle,
            tile: (right - left).hypot(bottom - top),
        })
    }

    fn project(&self, x: f64, y: f64, z: f64) -> Option<(f64, f64)> {
        let [at_x, at_y, at_z] = self.position;
        let (dx, dy, dz) = (x - at_x, y - at_y, z - at_z);
        let dot = |[a, b, c]: [f64; 3]| a * dx + b * dy + c * dz;
        let [right, up, forward] = self.axes;
        let depth = dot(forward);
        (depth > 0.0).then(|| {
            let scale = self.focal_pixels / depth;
            (
                self.width / 2.0 + scale * dot(right),
                self.height / 2.0 - scale * dot(up),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(row: u32, col: u32) -> UnitTile {
        UnitTile {
            key: "char_test".into(),
            col,
            row,
            height: 0,
            card_uid: None,
            player_index: None,
        }
    }

    fn placement(level: &str, width: u32, height: u32, row: u32) -> Placement {
        Placement {
            level: level.into(),
            width,
            height,
            units: vec![unit(row, 5)],
            camera: None,
        }
    }

    #[test]
    fn matches_health_bars_measured_in_a_battle_screenshot() {
        let season = placement(
            "Activities/ACT3AUTOCHESS/level_act3autochess_m01",
            55,
            36,
            30,
        );
        let camera = Camera::battle(&season, None, Some(None), 5120, 2160).unwrap();
        // Health bar centers found in a 5120×2160 capture of the m01 board.
        for (row, col, x, y) in [
            (30, 3, 2148.5, 816.0),
            (30, 6, 2919.9, 817.8),
            (31, 4, 2398.5, 1032.0),
            (31, 7, 3205.5, 1032.0),
        ] {
            let spot = camera.spot(&unit(row, col)).unwrap();
            assert!((spot.x - x).abs() < 4.0, "{row},{col}: x {}", spot.x);
            assert!((spot.y - y).abs() < 5.0, "{row},{col}: y {}", spot.y);
            assert!((240.0..280.0).contains(&spot.tile), "tile {}", spot.tile);
        }
        // The same view at another size scales with it.
        let small = Camera::battle(&season, None, Some(None), 2560, 1080)
            .unwrap()
            .spot(&unit(31, 4))
            .unwrap();
        assert!((small.x - 1199.25).abs() < 2.0 && (small.y - 516.0).abs() < 3.0);
    }

    #[test]
    fn matches_health_bars_measured_in_the_arena_panorama() {
        let arena = placement(
            "Activities/ACT3AUTOCHESS/level_act3autochess_m05",
            55,
            36,
            16,
        );
        let camera = Camera::battle(&arena, None, Some(None), 3199, 1349).unwrap();
        // Health bar centers found in a 3199×1349 capture of an arena battle.
        for (row, col, height, x, y) in [
            (15, 6, 0, 1086.0, 562.0),
            (16, 8, 0, 1332.5, 672.0),
            (17, 7, 0, 1189.0, 790.0),
            (17, 2, 1, 475.0, 763.0),
        ] {
            let spot = camera
                .spot(&UnitTile {
                    height,
                    ..unit(row, col)
                })
                .unwrap();
            assert!((spot.x - x).abs() < 4.0, "{row},{col}: x {}", spot.x);
            assert!((spot.y - y).abs() < 4.0, "{row},{col}: y {}", spot.y);
        }
    }

    #[test]
    fn matches_the_other_home_board_and_shared_panorama() {
        let level = "Activities/ACT3AUTOCHESS/level_act3autochess_m06";
        // Full-resolution health bars from two battles at 5110 × 2150.
        for bars in [
            [
                (41, 2, 0, 2924.0, 1011.0),
                (40, 3, 0, 2665.0, 1247.0),
                (39, 4, 0, 2379.0, 1506.5),
                (43, 4, 0, 3542.5, 1506.5),
            ],
            [
                (29, 25, 1, 3020.5, 1421.0),
                (30, 25, 0, 3235.5, 1460.0),
                (29, 26, 0, 3026.5, 1679.0),
                (33, 26, 0, 3972.0, 1679.5),
            ],
        ] {
            let mut board = placement(level, 55, 36, 0);
            board.units = bars
                .map(|(col, row, height, _, _)| UnitTile {
                    height,
                    ..unit(row, col)
                })
                .into();
            let camera = Camera::battle(&board, None, Some(None), 5110, 2150).unwrap();
            for (unit, (_, _, _, x, y)) in board.units.iter().zip(bars) {
                let spot = camera.spot(unit).unwrap();
                assert!((spot.x - x).abs() < 4.0 && (spot.y - y).abs() < 4.0);
            }
        }
    }

    #[test]
    fn rejects_tiles_outside_the_calibrated_board_even_in_the_same_rows() {
        let level = "Activities/ACT3AUTOCHESS/level_act3autochess_m06";
        let mut board = placement(level, 55, 36, 4);
        board.units = vec![unit(4, 39), unit(3, 5)];
        assert!(Camera::battle(&board, None, Some(None), 5110, 2150).is_none());
        board.units[1] = unit(25, 29);
        assert!(Camera::battle(&board, None, Some(None), 5110, 2150).is_none());
    }

    fn sampled(position: [f32; 3]) -> CameraPose {
        CameraPose {
            position,
            rotation: [-0.258_819, 0.0, 0.0, 0.965_925_9],
            vertical_fov: 40.0,
        }
    }

    #[test]
    fn follows_details_and_return_without_another_placement_or_a_stale_fallback() {
        let board = placement(
            "Activities/ACT3AUTOCHESS/level_act3autochess_m01",
            55,
            36,
            30,
        );
        let tile = unit(30, 4);
        // Direct client samples and expected centers from the corresponding frustum planes.
        for (position, x, y) in [
            ([-22.4, -19.51, -9.26], 1222.75, 354.51),
            ([-20.000_002, -20.31, -9.26], 926.73, 274.53),
            ([-22.399_992, -19.510_002, -9.26], 1222.75, 354.51),
        ] {
            let spot = Camera::battle(&board, None, Some(Some(sampled(position))), 2600, 1080)
                .unwrap()
                .spot(&tile)
                .unwrap();
            assert!(
                (spot.x - x).abs() < 0.1 && (spot.y - y).abs() < 0.1,
                "{spot:?}"
            );
        }
        let invalid = CameraPose {
            rotation: [0.0; 4],
            ..sampled([-22.4, -19.51, -9.26])
        };
        assert!(Camera::battle(&board, None, Some(Some(invalid)), 2600, 1080).is_none());
        assert!(Camera::battle(&board, None, None, 2600, 1080).is_none());
        assert!(Camera::battle(&board, None, Some(None), 2600, 1080).is_some());
    }

    #[test]
    fn a_frame_camera_projects_without_a_camera_link_publication() {
        let level = "Activities/ACT3AUTOCHESS/level_act3autochess_m01";
        let mut board = placement(level, 55, 36, 30);
        let pose = sampled([-22.4, -19.51, -9.26]);
        let at = |board: &Placement, latest| {
            Camera::battle(board, None, latest, 2600, 1080)
                .and_then(|camera| camera.spot(&unit(30, 4)))
        };
        let linked = at(&board, Some(Some(pose))).unwrap();
        assert!(at(&board, None).is_none());
        board.camera = Some(pose);
        assert_eq!(at(&board, None), Some(linked));
        // It is this frame's camera, so it beats the fixed view, but not a newer publication.
        assert_eq!(at(&board, Some(None)), Some(linked));
        let newer = sampled([-20.000_002, -20.31, -9.26]);
        assert_ne!(at(&board, Some(Some(newer))), Some(linked));
        board.camera = Some(CameraPose {
            rotation: [0.0; 4],
            ..pose
        });
        assert!(at(&board, None).is_none());
    }

    #[test]
    fn other_seats_do_not_affect_the_fixed_view() {
        let level = "Activities/ACT3AUTOCHESS/level_act3autochess_m01";
        let seat = |row, col, seat| UnitTile {
            player_index: Some(seat),
            ..unit(row, col)
        };
        let mut board = placement(level, 55, 36, 30);
        board.units = vec![seat(30, 4, 1), seat(2, 40, 2)];
        let view = |board: &Placement, local| Camera::battle(board, local, Some(None), 2600, 1080);
        let camera = view(&board, Some(1)).unwrap();
        assert!(camera.spot(&board.units[0]).is_some());
        assert!(camera.spot(&board.units[1]).is_none());
        // No local tile, or an unknown local seat, leaves nothing to pick a view by.
        assert!(view(&board, Some(3)).is_none());
        assert!(view(&board, None).is_none());
    }

    #[test]
    fn clips_tiles_as_the_arena_switches_between_sides_and_panorama() {
        let mut board = placement(
            "Activities/ACT3AUTOCHESS/level_act3autochess_m06",
            55,
            36,
            22,
        );
        board.units = vec![unit(22, 22), unit(22, 33)];
        assert!(Camera::battle(&board, None, Some(None), 1920, 1080).is_none());
        for (position, visible) in [
            ([-5.4, -11.51, -8.76], [true, false]),
            ([0.0, -12.81, -11.76], [true, true]),
            ([5.6, -11.51, -8.76], [false, true]),
        ] {
            let camera =
                Camera::battle(&board, None, Some(Some(sampled(position))), 1920, 1080).unwrap();
            for (unit, visible) in board.units.iter().zip(visible) {
                assert_eq!(camera.spot(unit).is_some(), visible);
            }
        }
    }

    #[test]
    fn places_nothing_on_unfitted_maps_rows_or_narrow_windows() {
        let level = "Activities/ACT3AUTOCHESS/level_act3autochess_m05";
        let season = placement(level, 55, 36, 31);
        assert!(Camera::battle(&season, None, Some(None), 1920, 1080).is_some());
        assert!(Camera::battle(&season, None, Some(None), 1920, 1200).is_none());
        let other = placement("Obt/Main/level_main_01-07", 55, 36, 31);
        assert!(Camera::battle(&other, None, Some(None), 1920, 1080).is_none());
        let size = placement("Activities/ACT3AUTOCHESS/x", 40, 36, 31);
        assert!(Camera::battle(&size, None, Some(None), 1920, 1080).is_none());
        // Rows no view was fitted to, a board split across two views, and an empty board.
        assert!(
            Camera::battle(&placement(level, 55, 36, 25), None, Some(None), 1920, 1080).is_none()
        );
        let mut split = placement(level, 55, 36, 31);
        split.units.push(unit(16, 5));
        assert!(Camera::battle(&split, None, Some(None), 1920, 1080).is_none());
        split.units.clear();
        assert!(Camera::battle(&split, None, Some(None), 1920, 1080).is_none());
    }
}
