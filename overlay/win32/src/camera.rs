//! Where an operator stands on screen during a garrison protocol battle.
//!
//! The camera model is Arknights-Tile-Pos's (MIT, https://github.com/yuanyan3060/Arknights-Tile-Pos):
//! a perspective camera with a 40° vertical field of view, tilted 30° from looking straight
//! down, over a map whose tiles are one unit apart, centered on the origin, high ground 0.4
//! units up. The level data names the camera's shop and hand positions but not the battle
//! ones, so `VIEWS` were fitted to operators' health bars in screenshots of season 3 battles
//! (`act3autochess`), whose maps all share one size and one set of camera positions. They are
//! where the health bars are, just below each operator.
use crate::capture::{Placement, UnitTile};
use std::ops::RangeInclusive;

const HALF_FIELD_OF_VIEW: f64 = 20.0;
const TILT: f64 = 30.0;
const HIGH_GROUND: f64 = -0.4;
/// The camera by the map rows this player's operators stand in: their own board, and the
/// arena they share with an opponent, seen in its panorama view.
const VIEWS: [(RangeInclusive<u32>, [f64; 3]); 2] = [
    (28..=35, [-22.400, -19.175, -9.489]),
    (13..=20, [-16.974, -5.555, -12.178]),
];
const LEVELS: &str = "activities/act3autochess/";
const MAP: (u32, u32) = (55, 36);

/// The battle camera over a client area, if `placement` is a map it was fitted to, its
/// operators all stand in rows one fitted view shows, and the area is at least as wide as
/// 16:9: narrower windows move the camera, by an amount nobody has measured for battles.
pub struct Camera {
    width: f64,
    height: f64,
    map: (f64, f64),
    position: [f64; 3],
}

/// A tile's center on screen, relative to the client area, and the width of a tile there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
    pub tile: f64,
}

impl Camera {
    pub fn battle(placement: &Placement, width: i32, height: i32) -> Option<Self> {
        let fitted = placement.level.to_ascii_lowercase().starts_with(LEVELS)
            && (placement.width, placement.height) == MAP
            && height > 0
            && i64::from(width) * 9 >= i64::from(height) * 16;
        let (_, position) = VIEWS.iter().find(|(rows, _)| {
            fitted
                && !placement.units.is_empty()
                && placement.units.iter().all(|unit| rows.contains(&unit.row))
        })?;
        Some(Self {
            width: f64::from(width),
            height: f64::from(height),
            map: (f64::from(placement.width), f64::from(placement.height)),
            position: *position,
        })
    }

    pub fn spot(&self, unit: &UnitTile) -> Spot {
        let x = f64::from(unit.col) - (self.map.0 - 1.0) / 2.0;
        let y = (self.map.1 - 1.0) / 2.0 - f64::from(unit.row);
        let z = f64::from(unit.height) * HIGH_GROUND;
        let (left, _) = self.project(x - 0.5, y, z);
        let (right, _) = self.project(x + 0.5, y, z);
        let (center, middle) = self.project(x, y, z);
        Spot {
            x: center,
            y: middle,
            tile: right - left,
        }
    }

    /// Screen pixels of a world point.
    fn project(&self, x: f64, y: f64, z: f64) -> (f64, f64) {
        let [at_x, at_y, at_z] = self.position;
        let (dx, dy, dz) = (x - at_x, y - at_y, z - at_z);
        let (sin, cos) = TILT.to_radians().sin_cos();
        let (view_x, view_y, view_z) = (dx, cos * dy - sin * dz, -sin * dy - cos * dz);
        let focal = 1.0 / HALF_FIELD_OF_VIEW.to_radians().tan();
        let depth = -view_z;
        let ndc_x = focal * self.height / self.width * view_x / depth;
        let ndc_y = focal * view_y / depth;
        (
            (1.0 + ndc_x) / 2.0 * self.width,
            (1.0 - ndc_y) / 2.0 * self.height,
        )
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
        }
    }

    fn placement(level: &str, width: u32, height: u32, row: u32) -> Placement {
        Placement {
            level: level.into(),
            width,
            height,
            units: vec![unit(row, 5)],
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
        let camera = Camera::battle(&season, 5120, 2160).unwrap();
        // Health bar centers found in a 5120×2160 capture of the m01 board.
        for (row, col, x, y) in [
            (30, 3, 2148.5, 816.0),
            (30, 6, 2919.9, 817.8),
            (31, 4, 2398.5, 1032.0),
            (31, 7, 3205.5, 1032.0),
        ] {
            let spot = camera.spot(&unit(row, col));
            assert!((spot.x - x).abs() < 4.0, "{row},{col}: x {}", spot.x);
            assert!((spot.y - y).abs() < 5.0, "{row},{col}: y {}", spot.y);
            assert!((240.0..280.0).contains(&spot.tile), "tile {}", spot.tile);
        }
        // The same view at another size scales with it.
        let small = Camera::battle(&season, 2560, 1080)
            .unwrap()
            .spot(&unit(31, 4));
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
        let camera = Camera::battle(&arena, 3199, 1349).unwrap();
        // Health bar centers found in a 3199×1349 capture of an arena battle.
        for (row, col, height, x, y) in [
            (15, 6, 0, 1086.0, 562.0),
            (16, 8, 0, 1332.5, 672.0),
            (17, 7, 0, 1189.0, 790.0),
            (17, 2, 1, 475.0, 763.0),
        ] {
            let spot = camera.spot(&UnitTile {
                height,
                ..unit(row, col)
            });
            assert!((spot.x - x).abs() < 4.0, "{row},{col}: x {}", spot.x);
            assert!((spot.y - y).abs() < 4.0, "{row},{col}: y {}", spot.y);
        }
    }

    #[test]
    fn places_nothing_on_unfitted_maps_rows_or_narrow_windows() {
        let level = "Activities/ACT3AUTOCHESS/level_act3autochess_m05";
        let season = placement(level, 55, 36, 31);
        assert!(Camera::battle(&season, 1920, 1080).is_some());
        assert!(Camera::battle(&season, 1920, 1200).is_none());
        let other = placement("Obt/Main/level_main_01-07", 55, 36, 31);
        assert!(Camera::battle(&other, 1920, 1080).is_none());
        let size = placement("Activities/ACT3AUTOCHESS/x", 40, 36, 31);
        assert!(Camera::battle(&size, 1920, 1080).is_none());
        // Rows no view was fitted to, a board split across two views, and an empty board.
        assert!(Camera::battle(&placement(level, 55, 36, 25), 1920, 1080).is_none());
        let mut split = placement(level, 55, 36, 31);
        split.units.push(unit(16, 5));
        assert!(Camera::battle(&split, 1920, 1080).is_none());
        split.units.clear();
        assert!(Camera::battle(&split, 1920, 1080).is_none());
    }
}
