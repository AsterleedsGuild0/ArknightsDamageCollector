use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) const LAYOUT: &str = "windows-pc-2.8.01";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct OperatorDamage {
    pub physical: f64,
    pub arts: f64,
    pub true_damage: f64,
    pub elemental: f64,
    pub healing: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Frame {
    pub round_marker: u64,
    pub frame: u32,
    pub game_seconds: f64,
    pub ended: bool,
    /// The current view is local, but the cumulative table may include another view.
    pub estimated: bool,
    pub operators: BTreeMap<String, OperatorDamage>,
    /// Where this player's operators stand; only during battles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<Board>,
}

/// The battle map and the tiles this player's deployed operators stand on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Board {
    /// The game's level path, such as `Activities/ACT3AUTOCHESS/level_act3autochess_m01`.
    pub level: String,
    pub width: u32,
    pub height: u32,
    pub units: Vec<UnitTile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<crate::protocol::CameraPose>,
}

/// A deployed operator's tile: `col` from the left and `row` from the top of the map, and the
/// tile's height type (0 ground, 1 high ground).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct UnitTile {
    pub key: String,
    pub col: u32,
    pub row: u32,
    pub height: u32,
}

pub(crate) struct Observation {
    pub frame: Frame,
    pub counters_carried_forward: bool,
}

#[derive(Default)]
pub(crate) struct RoundHistory {
    last: Option<Observation>,
    resumed: bool,
}

impl RoundHistory {
    /// A fresh snapshot restores an expired overlay even if the clock stood still.
    pub fn resume(&mut self) {
        self.resumed = true;
    }

    pub fn observe(&mut self, mut frame: Frame) -> Option<&Observation> {
        let counters_carried_forward = frame.operators.is_empty();
        let resumed = std::mem::take(&mut self.resumed) && !frame.ended;
        let previous = self
            .last
            .as_ref()
            .filter(|last| last.frame.round_marker == frame.round_marker);
        if let Some(last) = previous {
            // The clock can keep running after local completion while other players finish.
            if last.frame.ended
                && (!frame.ended
                    || counters_carried_forward
                    || (!last.counters_carried_forward
                        && last.frame.estimated == frame.estimated
                        && last.frame.operators == frame.operators))
            {
                return None;
            }
            if counters_carried_forward {
                if !frame.ended {
                    return None;
                }
                frame.operators.clone_from(&last.frame.operators);
                frame.estimated = last.frame.estimated;
            }
            if !resumed
                && last.frame == frame
                && last.counters_carried_forward == counters_carried_forward
            {
                return None;
            }
        } else if counters_carried_forward {
            return None;
        }
        Some(self.last.insert(Observation {
            frame,
            counters_carried_forward,
        }))
    }
}

#[derive(Serialize)]
struct Entry<'a> {
    schema_version: u32,
    source_layout: &'static str,
    capture_id: &'a str,
    stream_id: u64,
    sequence: u64,
    counters_carried_forward: bool,
    #[serde(flatten)]
    frame: &'a Frame,
}

pub(crate) struct Recorder {
    id: String,
    path: PathBuf,
    file: Option<BufWriter<File>>,
}

impl Recorder {
    pub fn new(directory: PathBuf) -> io::Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let id = format!("{}-{}", nonce, std::process::id());
        let path = directory.join(format!("{id}.jsonl"));
        Ok(Self {
            id,
            path,
            file: None,
        })
    }

    pub fn append(
        &mut self,
        stream_id: u64,
        sequence: u64,
        observation: &Observation,
    ) -> io::Result<()> {
        let sink = match &mut self.file {
            Some(sink) => sink,
            slot @ None => {
                let parent = self
                    .path
                    .parent()
                    .expect("recording path includes an output directory");
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&self.path)?;
                eprintln!("Recording to {}", self.path.display());
                slot.insert(BufWriter::new(file))
            }
        };
        serde_json::to_writer(
            &mut *sink,
            &Entry {
                schema_version: crate::protocol::SCHEMA_VERSION,
                source_layout: LAYOUT,
                capture_id: &self.id,
                stream_id,
                sequence,
                counters_carried_forward: observation.counters_carried_forward,
                frame: &observation.frame,
            },
        )?;
        sink.write_all(b"\n")?;
        sink.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(round_marker: u64, value: f64) -> Frame {
        Frame {
            round_marker,
            frame: 57,
            game_seconds: 2.5,
            ended: false,
            estimated: false,
            operators: [(
                "char_test".into(),
                OperatorDamage {
                    physical: value,
                    arts: 0.25,
                    true_damage: 0.0,
                    elemental: 4.5,
                    healing: 17.25,
                },
            )]
            .into(),
            board: Some(Board {
                level: "Activities/ACT3AUTOCHESS/level_act3autochess_m01".into(),
                width: 55,
                height: 36,
                units: vec![UnitTile {
                    key: "char_test".into(),
                    col: 4,
                    row: 30,
                    height: 0,
                }],
                camera: None,
            }),
        }
    }

    #[test]
    fn camera_motion_at_the_same_tick_is_recorded_once_per_change() {
        let mut history = RoundHistory::default();
        let mut sample = frame(1, 50.0);
        for x in [-22.4, -20.0, -22.4] {
            sample.board.as_mut().unwrap().camera = Some(crate::protocol::CameraPose {
                position: [x, -19.51, -9.26],
                rotation: [-0.258_819, 0.0, 0.0, 0.965_925_9],
                vertical_fov: 40.0,
            });
            let observed = history.observe(sample.clone()).unwrap();
            assert_eq!(observed.frame, sample);
            assert!(history.observe(sample.clone()).is_none());
        }
    }

    #[test]
    fn an_empty_teardown_does_not_erase_damage_or_duplicate_the_end() {
        let mut history = RoundHistory::default();
        let raw = frame(2, 123.75);
        assert_eq!(
            history.observe(raw.clone()).map(|item| &item.frame),
            Some(&raw)
        );
        assert!(history.observe(raw.clone()).is_none());
        let mut empty = raw.clone();
        empty.operators.clear();
        assert!(history.observe(empty.clone()).is_none());
        empty.ended = true;
        let accepted = history.observe(empty.clone()).unwrap();
        assert!(accepted.frame.ended);
        assert!(accepted.counters_carried_forward);
        assert_eq!(accepted.frame.operators, raw.operators);
        assert!(history.observe(empty.clone()).is_none());
        let mut confirmed = raw.clone();
        confirmed.ended = true;
        let accepted = history.observe(confirmed).unwrap();
        assert!(!accepted.counters_carried_forward);
        assert!(history.observe(empty).is_none());
        assert!(history.observe(raw).is_none());
    }

    #[test]
    fn resume_republishes_a_frozen_clock_once_and_carry_preserves_quality() {
        let mut history = RoundHistory::default();
        let mut current = frame(1, 11.0);
        current.estimated = true;
        history.observe(current.clone()).unwrap();
        history.resume();
        assert_eq!(history.observe(current.clone()).unwrap().frame, current);
        assert!(history.observe(current.clone()).is_none());
        current.ended = true;
        current.estimated = false;
        current.operators.clear();
        let end = history.observe(current.clone()).unwrap();
        assert!(end.counters_carried_forward && end.frame.estimated);
        history.resume();
        assert!(history.observe(current).is_none());
    }

    #[test]
    fn a_real_settlement_correction_survives_and_no_damage_crosses_rounds() {
        let mut history = RoundHistory::default();
        history.observe(frame(2, 10.0));
        let mut final_frame = frame(2, 27.5);
        final_frame.ended = true;
        assert_eq!(
            history.observe(final_frame.clone()).map(|item| &item.frame),
            Some(&final_frame)
        );

        let mut corrected = final_frame;
        corrected.frame += 30;
        corrected.game_seconds += 1.0;
        assert!(history.observe(corrected.clone()).is_none());
        corrected.operators.get_mut("char_test").unwrap().healing = 28.0;
        assert_eq!(
            history.observe(corrected.clone()).map(|item| &item.frame),
            Some(&corrected)
        );

        let mut next_empty = frame(3, 0.0);
        next_empty.operators.clear();
        next_empty.ended = true;
        assert!(history.observe(next_empty).is_none());
        let next = frame(3, 0.0);
        assert_eq!(
            history.observe(next.clone()).map(|item| &item.frame),
            Some(&next)
        );
    }

    #[test]
    fn appended_lines_are_readable_before_the_recorder_closes() -> io::Result<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "arknights-damage-test-{}-{now}",
            std::process::id()
        ));
        let mut recorder = Recorder::new(dir.clone())?;
        assert!(!dir.exists());
        let mut first = frame(2, 123.75);
        first.board.as_mut().unwrap().camera = Some(crate::protocol::CameraPose {
            position: [-22.4, -19.51, -9.26],
            rotation: [-0.258_819, 0.0, 0.0, 0.965_925_9],
            vertical_fov: 40.0,
        });
        let mut last = first.clone();
        last.ended = true;
        last.board = None;
        let mut history = RoundHistory::default();
        recorder.append(8, 3, history.observe(first.clone()).unwrap())?;
        let mut ended_without_counters = last.clone();
        ended_without_counters.operators.clear();
        recorder.append(8, 7, history.observe(ended_without_counters).unwrap())?;
        let text = fs::read_to_string(&recorder.path)?;
        assert!(text.ends_with('\n'));
        let mut lines = text.lines();
        for (expected, carried, sequence) in [(first, false, 3), (last, true, 7)] {
            let value: serde_json::Value = serde_json::from_str(lines.next().unwrap())?;
            assert_eq!(value["schema_version"], crate::protocol::SCHEMA_VERSION);
            assert_eq!(value["sequence"], sequence);
            assert_eq!(value["estimated"], false);
            assert_eq!(value["operators"]["char_test"]["healing"], 17.25);
            if carried {
                assert!(value.get("board").is_none());
            } else {
                assert_eq!(value["board"]["units"][0]["row"], 30);
                assert_eq!(value["board"]["camera"]["vertical_fov"], 40.0);
            }
            assert_eq!(value["stream_id"], 8);
            assert_eq!(value["capture_id"], recorder.id);
            assert_eq!(value["counters_carried_forward"], carried);
            assert_eq!(serde_json::from_value::<Frame>(value)?, expected);
        }
        assert_eq!(lines.next(), None);
        drop(recorder);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
