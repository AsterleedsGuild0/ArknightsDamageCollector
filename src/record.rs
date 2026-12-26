use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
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

/// Cumulative damage and healing for one deployed operator instance, identified by owning seat and
/// card UID. Omitted by the built-in read-only collector, which only observes aggregated tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct OperatorInstance {
    pub key: String,
    pub card_uid: u32,
    pub player_index: u32,
    #[serde(flatten)]
    pub counters: OperatorDamage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Frame {
    pub round_marker: u64,
    pub frame: u32,
    pub game_seconds: f64,
    pub ended: bool,
    /// The current view is local, but the cumulative table may include another view.
    pub estimated: bool,
    /// Local player's seat index when verified, for matching `player_index` fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_seat: Option<u32>,
    pub operators: BTreeMap<String, OperatorDamage>,
    /// Optional per-instance cumulative breakdown from an instance-aware collector.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<OperatorInstance>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player_index: Option<u32>,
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
        // Every line has local counters. Instances alone, such as another seat's first damage,
        // wait for them, and a settlement that has only those keeps the last local counters.
        let counters_carried_forward = frame.operators.is_empty();
        let resumed = std::mem::take(&mut self.resumed) && !frame.ended;
        let previous = self
            .last
            .as_ref()
            .filter(|last| last.frame.round_marker == frame.round_marker);
        if let Some(last) = previous {
            // The clock can keep running after local completion while other players finish.
            if last.frame.ended {
                let unchanged = if counters_carried_forward {
                    frame.instances.is_empty() || last.frame.instances == frame.instances
                } else {
                    !last.counters_carried_forward
                        && last.frame.estimated == frame.estimated
                        && last.frame.operators == frame.operators
                        && last.frame.instances == frame.instances
                };
                if !frame.ended || unchanged {
                    return None;
                }
            }
            if counters_carried_forward {
                if !frame.ended {
                    return None;
                }
                frame.operators.clone_from(&last.frame.operators);
                if frame.instances.is_empty() {
                    frame.instances.clone_from(&last.frame.instances);
                }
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

const ARCHIVE_LIMIT: usize = 32 * 1024 * 1024;

pub(crate) enum Publication<'a> {
    Recording(bool),
    Flush,
    Snapshot(u64, u64, &'a Observation),
}

pub(crate) struct Recorder {
    id: String,
    path: PathBuf,
    file: Option<File>,
    line: Vec<u8>,
    recording: bool,
    pending: Vec<u8>,
    group: Option<(u64, u64)>,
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
            line: Vec::new(),
            recording: false,
            pending: Vec::new(),
            group: None,
        })
    }

    pub fn apply(&mut self, item: Publication<'_>, live: Option<&mut dyn Write>) -> io::Result<()> {
        match item {
            Publication::Recording(enabled) => self.set_recording(enabled),
            Publication::Flush => self.flush(),
            Publication::Snapshot(stream, seq, observation) => {
                self.publish(stream, seq, observation, live)
            }
        }
    }

    fn set_recording(&mut self, enabled: bool) -> io::Result<()> {
        if !enabled {
            self.flush()?;
            self.pending = Vec::new();
        }
        self.recording = enabled;
        Ok(())
    }

    /// Serialize once. The overlay receives the line immediately even when no archive exists.
    fn publish(
        &mut self,
        stream_id: u64,
        sequence: u64,
        observation: &Observation,
        live: Option<&mut dyn Write>,
    ) -> io::Result<()> {
        self.line.clear();
        serde_json::to_writer(
            &mut self.line,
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
        self.line.push(b'\n');
        let delivery = live.map_or(Ok(()), |sink| {
            sink.write_all(&self.line)?;
            sink.flush()
        });
        if self.recording {
            let group = (stream_id, observation.frame.round_marker);
            if self.group != Some(group) {
                self.flush()?;
                self.group = Some(group);
            }
            self.buffer(ARCHIVE_LIMIT)?;
            if observation.frame.ended {
                self.flush()?;
            }
        }
        delivery
    }

    /// Flush whole lines, never half of a snapshot. A validated line fits in the IPC limit.
    fn buffer(&mut self, limit: usize) -> io::Result<()> {
        if self.pending.len() + self.line.len() > limit {
            self.flush()?;
        }
        if self.pending.len() + self.line.len() > self.pending.capacity()
            && self.pending.capacity() > limit / 2
        {
            self.pending.reserve_exact(limit - self.pending.len());
        }
        self.pending.extend_from_slice(&self.line);
        if self.pending.len() >= limit {
            self.flush()?;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        // Never replay a partially written batch during finalization after an I/O error.
        let mut pending = std::mem::take(&mut self.pending);
        let sink = match &mut self.file {
            Some(sink) => sink,
            slot @ None => {
                if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent)?;
                }
                let file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&self.path)?;
                let _ = writeln!(io::stderr(), "Recording to {}", self.path.display());
                slot.insert(file)
            }
        };
        sink.write_all(&pending)?;
        sink.flush()?;
        pending.clear();
        self.pending = pending;
        Ok(())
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
            local_seat: Some(1),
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
            instances: Vec::new(),
            board: Some(Board {
                level: "Activities/ACT3AUTOCHESS/level_act3autochess_m01".into(),
                width: 55,
                height: 36,
                units: vec![UnitTile {
                    key: "char_test".into(),
                    col: 4,
                    row: 30,
                    height: 0,
                    card_uid: Some(40),
                    player_index: Some(1),
                }],
                camera: None,
            }),
        }
    }

    #[test]
    fn v5_carries_instances_forward_and_omits_empty_instances_in_jsonl() {
        let mut history = RoundHistory::default();
        let mut live = frame(1, 50.0);
        live.instances.push(OperatorInstance {
            key: "char_test".into(),
            card_uid: 40,
            player_index: 1,
            counters: OperatorDamage {
                physical: 50.0,
                arts: 0.25,
                true_damage: 0.0,
                elemental: 4.5,
                healing: 17.25,
            },
        });
        assert!(history.observe(live.clone()).is_some());
        let carried = history
            .observe(Frame {
                ended: true,
                operators: BTreeMap::new(),
                instances: Vec::new(),
                board: None,
                ..live.clone()
            })
            .unwrap();
        assert!(carried.counters_carried_forward);
        assert_eq!(carried.frame.instances, live.instances);

        let empty_json = serde_json::to_value(frame(2, 10.0)).unwrap();
        assert_eq!(empty_json["local_seat"], 1);
        assert!(empty_json.get("instances").is_none());
        assert_eq!(empty_json["board"]["units"][0]["card_uid"], 40);
        assert_eq!(empty_json["board"]["units"][0]["player_index"], 1);
    }

    #[test]
    fn instances_alone_never_publish_a_line_without_local_counters() {
        let mate = |physical| OperatorInstance {
            key: "char_test".into(),
            card_uid: 90,
            player_index: 2,
            counters: OperatorDamage {
                physical,
                arts: 0.0,
                true_damage: 0.0,
                elemental: 0.0,
                healing: 0.0,
            },
        };
        let mut history = RoundHistory::default();
        let mut first = frame(1, 50.0);
        first.operators.clear();
        first.instances = vec![mate(900.0)];
        assert!(history.observe(first.clone()).is_none());
        first.ended = true;
        assert!(history.observe(first).is_none());

        let live = Frame {
            instances: vec![mate(900.0)],
            ..frame(1, 50.0)
        };
        assert!(history.observe(live.clone()).is_some());
        let settled = history
            .observe(Frame {
                ended: true,
                operators: BTreeMap::new(),
                instances: vec![mate(950.0)],
                ..live.clone()
            })
            .unwrap();
        assert!(settled.counters_carried_forward);
        assert_eq!(settled.frame.operators, live.operators);
        assert_eq!(settled.frame.instances, [mate(950.0)]);
    }

    #[test]
    fn instances_keep_settling_while_the_local_table_stays_empty() {
        let mate = |physical| OperatorInstance {
            key: "char_test".into(),
            card_uid: 90,
            player_index: 2,
            counters: OperatorDamage {
                physical,
                arts: 0.0,
                true_damage: 0.0,
                elemental: 0.0,
                healing: 0.0,
            },
        };
        let live = Frame {
            instances: vec![mate(900.0)],
            ..frame(1, 120.0)
        };
        let end = |instances: Vec<OperatorInstance>| Frame {
            ended: true,
            operators: BTreeMap::new(),
            instances,
            ..live.clone()
        };
        // The first end has no tables at all, or already has newer instances.
        for (first, settled) in [(vec![], 900.0), (vec![mate(950.0)], 950.0)] {
            let mut history = RoundHistory::default();
            history.observe(live.clone()).unwrap();
            let carried = history.observe(end(first.clone())).unwrap();
            assert!(carried.counters_carried_forward);
            assert_eq!(carried.frame.instances, [mate(settled)]);
            assert!(history.observe(end(first)).is_none());
            assert!(history.observe(end(vec![])).is_none());

            let later = history.observe(end(vec![mate(975.0)])).unwrap();
            assert!(later.counters_carried_forward);
            assert_eq!(later.frame.operators, live.operators);
            assert_eq!(later.frame.instances, [mate(975.0)]);
            assert!(history.observe(end(vec![mate(975.0)])).is_none());
            assert!(history.observe(end(vec![])).is_none());

            // The local table returns: first as a confirmation, then with a correction.
            let mut restored = Frame {
                ended: true,
                instances: vec![mate(975.0)],
                ..live.clone()
            };
            let confirmed = history.observe(restored.clone()).unwrap();
            assert!(!confirmed.counters_carried_forward);
            assert_eq!(confirmed.frame, restored);
            assert!(history.observe(restored.clone()).is_none());
            restored.operators.get_mut("char_test").unwrap().physical = 130.0;
            assert_eq!(history.observe(restored.clone()).unwrap().frame, restored);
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
    fn empty_group_and_intermediate_phase_flush_only_preceding_rows() -> io::Result<()> {
        use crate::{Message, Phase, Stream};
        let dir = std::env::temp_dir().join(format!(
            "adc-boundary-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut recorder = Recorder::new(dir.clone())?;
        let mut stream = Stream::new(1);
        let mut live = Vec::new();
        let mut empty = frame(2, 0.);
        empty.operators.clear();
        let _ = stream.dispatch(
            [
                Message::Recording(true),
                Message::Frame(frame(1, 20.)),
                Message::Frame(empty),
            ]
            .into_iter()
            .map(Ok),
            |_| Ok(()),
            |item| recorder.apply(item, Some(&mut live)),
        )?;
        assert_eq!(fs::read(&recorder.path)?, live);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&live)?["round_marker"],
            1
        );
        let _ = stream.dispatch(
            [
                Message::Frame(frame(2, 30.)),
                Message::State(Phase::Preparing),
                Message::Frame(frame(2, 40.)),
            ]
            .into_iter()
            .map(Ok),
            |_| Ok(()),
            |item| recorder.apply(item, Some(&mut live)),
        )?;
        let archived = fs::read_to_string(&recorder.path)?;
        assert_eq!(archived.lines().count(), 2);
        assert_eq!(std::str::from_utf8(&live).unwrap().lines().count(), 3);
        assert!(live.starts_with(archived.as_bytes()));
        recorder.flush()?;
        assert_eq!(fs::read(&recorder.path)?, live);
        drop(recorder);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn stop_reports_a_failed_first_write_after_three_live_observations() -> io::Result<()> {
        for fail in [false, true] {
            let dir = std::env::temp_dir().join(format!(
                "adc-stop-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let output = dir.join("captures");
            fs::create_dir_all(&output)?;
            let mut recorder = Recorder::new(output.clone())?;
            let mut live = Vec::new();
            let mut stream = crate::Stream::new(1);
            let messages = std::iter::once(crate::Message::Recording(true))
                .chain([0., 100., 1020.].map(|amount| crate::Message::Frame(frame(1, amount))));
            let _ = stream.dispatch(
                messages.map(Ok),
                |_| Ok(()),
                |item| recorder.apply(item, Some(&mut live)),
            )?;
            assert_eq!(std::str::from_utf8(&live).unwrap().lines().count(), 3);
            assert!(!recorder.path.exists());
            if fail {
                fs::rename(&output, dir.join("original"))?;
                fs::write(&output, b"not a directory")?;
                assert!(recorder.flush().is_err());
                assert!(!recorder.path.exists());
                assert_eq!(fs::read(&output)?, b"not a directory");
            } else {
                recorder.flush()?;
                assert_eq!(fs::read(&recorder.path)?, live);
            }
            drop(recorder);
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    #[test]
    fn live_delivery_needs_no_file_and_settlement_flushes_the_enabled_history() -> io::Result<()> {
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
        let mut live = Vec::new();
        recorder.publish(
            8,
            2,
            history.observe(frame(2, 100.)).unwrap(),
            Some(&mut live),
        )?;
        recorder.flush()?;
        assert!(!dir.exists());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&live)?["sequence"],
            2
        );
        live.clear();
        recorder.set_recording(true)?;
        recorder.publish(
            8,
            3,
            history.observe(first.clone()).unwrap(),
            Some(&mut live),
        )?;
        assert!(!dir.exists());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&live)?["sequence"],
            3
        );
        let mut ended_without_counters = last.clone();
        ended_without_counters.operators.clear();
        recorder.publish(
            8,
            7,
            history.observe(ended_without_counters).unwrap(),
            Some(&mut live),
        )?;
        let text = fs::read_to_string(&recorder.path)?;
        assert_eq!(text.as_bytes(), live);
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
        recorder.publish(8, 8, history.observe(frame(3, 1.)).unwrap(), None)?;
        recorder.publish(8, 9, history.observe(frame(4, 2.)).unwrap(), None)?;
        assert_eq!(fs::read_to_string(&recorder.path)?.lines().count(), 3);
        recorder.set_recording(false)?;
        recorder.publish(8, 10, history.observe(frame(4, 3.)).unwrap(), None)?;
        recorder.flush()?;
        let sequences: Vec<_> = fs::read_to_string(&recorder.path)?
            .lines()
            .map(|line| {
                serde_json::from_str::<serde_json::Value>(line).unwrap()["sequence"]
                    .as_u64()
                    .unwrap()
            })
            .collect();
        assert_eq!(sequences, [3, 7, 8, 9]);
        recorder.set_recording(true)?;
        let mut closed = &mut [][..];
        let failed = recorder.publish(
            8,
            11,
            history.observe(frame(4, 4.)).unwrap(),
            Some(&mut closed),
        );
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::WriteZero);
        recorder.flush()?;
        let archived = fs::read_to_string(&recorder.path)?;
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(archived.lines().last().unwrap())?["sequence"],
            11
        );
        recorder.line = b"{\"a\":1}\n".to_vec();
        recorder.buffer(2 * recorder.line.len())?;
        recorder.line = b"{\"a\":2}\n".to_vec();
        recorder.buffer(2 * recorder.line.len())?;
        assert!(fs::read_to_string(&recorder.path)?.ends_with("{\"a\":1}\n{\"a\":2}\n"));
        drop(recorder);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
