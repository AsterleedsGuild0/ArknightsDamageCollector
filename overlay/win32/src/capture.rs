//! Reconciles one collector child's status pipe and capture file. Both identify the same polls
//! by `(stream_id, sequence)`. Rows are cumulative snapshots, never deltas.
use crate::protocol::{Event, MAX_SAMPLE_GAP_SECONDS, Phase, SCHEMA_VERSION};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Minimum span of game time behind a recent DPS or HPS figure.
pub const WINDOW: f64 = 5.0;
/// Game time kept for the curve: its longest span plus the span behind its oldest rate.
const HISTORY: f64 = 600.0 + WINDOW;
/// A missing or delayed file tail must not accumulate an unbounded ledger of status events.
const MAX_PENDING_GAPS: usize = 64;

#[derive(Deserialize)]
struct Entry {
    schema_version: u32,
    stream_id: u64,
    sequence: u64,
    round_marker: u64,
    game_seconds: f64,
    ended: bool,
    estimated: bool,
    operators: BTreeMap<String, Counters>,
    #[serde(default)]
    board: Option<Placement>,
}

/// The battle map and the tiles the player's deployed operators stand on.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Placement {
    pub level: String,
    pub width: u32,
    pub height: u32,
    pub units: Vec<UnitTile>,
}

/// An operator's tile: `col` from the left and `row` from the top, and its height type.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UnitTile {
    pub key: String,
    pub col: u32,
    pub row: u32,
    pub height: u32,
}

#[derive(Deserialize)]
struct Counters {
    physical: f64,
    arts: f64,
    true_damage: f64,
    elemental: f64,
    healing: f64,
}

pub struct Row {
    /// The operator's key, such as `char_143_ghost`.
    pub key: String,
    pub estimated: bool,
    pub damage: f64,
    /// Of the round's damage by all operators.
    pub share: f64,
    pub dps: Option<f64>,
    pub hps: Option<f64>,
}

pub type Totals = BTreeMap<String, f64>;

/// One line of the round: cumulative damage and healing per operator at a game time.
pub struct Sample {
    sequence: u64,
    estimated: bool,
    pub seconds: f64,
    pub damage: Totals,
    pub healing: Totals,
}

/// The rate of `value` up to `samples[at]`, over the newest earlier sample at least `WINDOW`
/// before it, else the oldest; `None` until that spans a second.
pub fn rate(samples: &VecDeque<Sample>, at: usize, value: impl Fn(&Sample) -> f64) -> Option<f64> {
    let now = &samples[at];
    let base = samples
        .range(..at)
        .rev()
        .find(|base| now.seconds - base.seconds >= WINDOW)
        .or_else(|| samples.front())?;
    let span = now.seconds - base.seconds;
    (span >= 1.0).then(|| (value(now) - value(base)) / span)
}

/// An operator's counter in `totals`; one without a counter has 0.
pub fn total(totals: &Totals, key: &str) -> f64 {
    totals.get(key).copied().unwrap_or(0.0)
}

/// Sequence numbers and round markers both restart when the collector opens a new stream.
type Position = (u64, u64);

impl Event {
    fn position(self) -> Position {
        (self.stream_id, self.sequence)
    }

    fn local_round(self) -> Option<(u64, u64)> {
        (self.round_marker != 0).then_some((self.stream_id, self.round_marker))
    }

    fn gap(self) -> bool {
        self.round_marker == 0 || self.phase == Phase::Starting
    }
}

struct Retention {
    from: Position,
    since: Instant,
    expired: bool,
}

/// One Board belongs to one capture file (and hence one capture_id). A local round, the latest
/// lifecycle state and the latest snapshot have independent high-water marks: a later nonlocal
/// status can retire labels without rejecting an earlier, still unread settlement correction.
pub struct Board {
    round: Option<(u64, u64)>,
    latest: Option<(Event, Instant)>,
    last_record: Position,
    /// Breaks ahead of the file tail. Retain the last observed graph until fresh data arrives,
    /// then start a new trace rather than interpolate across the unobserved interval.
    gaps: VecDeque<Position>,
    /// Older gaps compacted when the pipe has outrun the file. In that prefix only cumulative
    /// snapshots are safe: until the tail catches up, take no differences between them.
    uncertain_through: Position,
    samples: VecDeque<Sample>,
    placement: Option<Placement>,
    keep: Option<Duration>,
    retention: Option<Retention>,
}

impl Board {
    pub fn new(keep: Option<Duration>) -> Self {
        Self {
            round: None,
            latest: None,
            last_record: (0, 0),
            gaps: VecDeque::new(),
            uncertain_through: (0, 0),
            samples: VecDeque::new(),
            placement: None,
            keep,
            retention: None,
        }
    }

    /// A minute of a made-up battle, shown in edit mode while there is no real one.
    pub fn sample() -> Self {
        const OPERATORS: [(&str, f64, f64); 5] = [
            ("char_1012_skadi2", 2400.0, 60.0),
            ("char_103_angel", 1900.0, 0.0),
            ("char_172_svrash", 1300.0, 0.0),
            ("char_017_huang", 900.0, 0.0),
            ("char_128_plosis", 0.0, 750.0),
        ];
        let mut board = Self::new(None);
        for step in 0..=120 {
            let seconds = f64::from(step) / 2.0;
            // Cumulative, so never decreasing: the rate swings between 0.5 and 1.5 times `rate`.
            let counter = |rate: f64, phase: f64| {
                rate * (seconds + 3.5 * ((seconds / 7.0 + phase).sin() - phase.sin()))
            };
            let (mut damage, mut healing) = (Totals::new(), Totals::new());
            for (index, (key, dps, hps)) in OPERATORS.into_iter().enumerate() {
                damage.insert(key.into(), counter(dps, index as f64));
                healing.insert(key.into(), counter(hps, index as f64 + 0.5));
            }
            board.push(Sample {
                sequence: step as u64 + 1,
                estimated: false,
                seconds,
                damage,
                healing,
            });
        }
        board
    }

    /// Also applies to a battle that ended already, counting from when it ended.
    pub fn set_keep(&mut self, keep: Option<Duration>) {
        self.keep = keep;
    }

    fn observe(&mut self, entry: Entry, now: Instant) {
        let position = (entry.stream_id, entry.sequence);
        let round = (entry.stream_id, entry.round_marker);
        if entry.schema_version != SCHEMA_VERSION
            || entry.round_marker == 0
            || entry.sequence == 0
            || position <= self.last_record
            || self.round.is_some_and(|current| round < current)
        {
            return;
        }
        // A snapshot is itself evidence of a local frame, even before its stderr event arrives.
        let phase = if entry.ended {
            Phase::Settling
        } else if entry.operators.is_empty() {
            Phase::Starting
        } else {
            Phase::Capturing
        };
        self.follow(
            Event {
                stream_id: entry.stream_id,
                sequence: entry.sequence,
                round_marker: entry.round_marker,
                phase,
                estimated: entry.estimated,
            },
            now,
        );
        let mut interrupted = self.last_record < self.uncertain_through;
        self.last_record = position;
        while self.gaps.front().is_some_and(|&gap| gap <= position) {
            self.gaps.pop_front();
            interrupted = true;
        }
        if self.retention.as_ref().is_some_and(|hold| hold.expired) {
            return;
        }
        if interrupted
            || self.samples.back().is_some_and(|last| {
                last.estimated != entry.estimated
                    || !(0.0..=MAX_SAMPLE_GAP_SECONDS)
                        .contains(&(entry.game_seconds - last.seconds))
            })
        {
            self.samples.clear();
        }
        let (mut damage, mut healing) = (Totals::new(), Totals::new());
        for (key, c) in entry.operators {
            damage.insert(
                key.clone(),
                c.physical + c.arts + c.true_damage + c.elemental,
            );
            healing.insert(key, c.healing);
        }
        self.placement = entry.board.filter(|_| {
            phase == Phase::Capturing
                && self.latest_event().is_some_and(|event| {
                    event.phase == Phase::Capturing && event.position() == position
                })
        });
        self.push(Sample {
            sequence: entry.sequence,
            estimated: entry.estimated,
            seconds: entry.game_seconds,
            damage,
            healing,
        });
    }

    fn push(&mut self, sample: Sample) {
        let now = sample.seconds;
        self.samples.push_back(sample);
        // Keep the newest sample at least HISTORY old as the oldest rate's baseline.
        while self.samples.len() > 2 && now - self.samples[1].seconds >= HISTORY {
            self.samples.pop_front();
        }
    }

    /// Applies each wire event immediately. In particular, marker-zero PRELOAD/BEGIN is not
    /// proof of another local round. A local event and its JSON record may arrive in either order.
    pub fn follow(&mut self, event: Event, now: Instant) {
        if event.sequence == 0 {
            return;
        }
        let position = event.position();
        let mut new_round = false;
        if let Some(round) = event.local_round() {
            if self.round.is_some_and(|current| round < current) {
                return;
            }
            if self.round != Some(round) {
                self.samples.clear();
                self.placement = None;
                self.round = Some(round);
                new_round = true;
            }
        }

        if event.gap() {
            if position <= self.last_record {
                // The file won the race. Keep samples already observed *after* this gap.
                if self.last_record.0 == event.stream_id && position < self.last_record {
                    while self
                        .samples
                        .front()
                        .is_some_and(|s| s.sequence <= event.sequence)
                    {
                        self.samples.pop_front();
                    }
                }
            } else if position > self.uncertain_through {
                // Events are ordered on the pipe; an inferred frame can arrive via the other
                // transport. Keep distinct boundaries even if the intervening start was missed.
                let at = self.gaps.partition_point(|&gap| gap < position);
                if self.gaps.get(at) != Some(&position) {
                    self.gaps.insert(at, position);
                    if self.gaps.len() > MAX_PENDING_GAPS {
                        self.uncertain_through = self.gaps.pop_front().expect("full gap ledger");
                    }
                }
            }
        }

        let active =
            event.round_marker != 0 && matches!(event.phase, Phase::Starting | Phase::Capturing);
        if let Some((latest, received)) = self.latest
            && position <= latest.position()
        {
            // If a start event was missed, a belated local frame can still establish that
            // the current retention interval belongs to a later battle, not the earlier hold.
            if (active || new_round)
                && self
                    .retention
                    .as_ref()
                    .is_some_and(|hold| hold.from < position && position < latest.position())
            {
                let paused_while_active =
                    active && matches!(latest.phase, Phase::Paused | Phase::Rechecking);
                self.retention = (!paused_while_active).then_some(Retention {
                    from: latest.position(),
                    since: received,
                    expired: false,
                });
            }
            return;
        }
        self.latest = Some((event, now));
        self.placement = None;
        if active {
            if !new_round && self.retention.as_ref().is_some_and(|hold| hold.expired) {
                // Reopening this marker requires fresh rows; never resurrect a pre-gap row
                // still buffered in the file after the resumption event.
                self.last_record = self.last_record.max((event.stream_id, event.sequence - 1));
            }
            self.retention = None;
        } else if new_round
            || self.retention.is_none() && !matches!(event.phase, Phase::Paused | Phase::Rechecking)
        {
            self.retention = Some(Retention {
                from: position,
                since: now,
                expired: false,
            });
        }
    }

    /// Discovery notices have no poll sequence. Once a worker is gone no poll in *that
    /// stream* can reactivate labels; its buffered JSON rows can still correct the held result.
    pub fn disconnect(&mut self, stream_id: u64, now: Instant) {
        self.follow(
            Event {
                stream_id,
                sequence: u64::MAX,
                round_marker: 0,
                phase: Phase::Loading,
                estimated: false,
            },
            now,
        );
    }

    pub fn latest_event(&self) -> Option<Event> {
        self.latest.map(|(event, _)| event)
    }

    /// Whether the totals actually shown (possibly retained from before a gap) are estimates.
    pub fn estimated(&self) -> bool {
        self.samples.back().is_some_and(|sample| sample.estimated)
    }

    /// A correction does not extend the retention deadline. Expiry hides values, not the
    /// round's identity: the same marker can legitimately resume with a newer local frame.
    pub fn expire(&mut self, now: Instant) -> bool {
        if let (Some(hold), Some(keep)) = (&mut self.retention, self.keep)
            && !hold.expired
            && now.duration_since(hold.since) >= keep
        {
            hold.expired = true;
            self.samples.clear();
            self.placement = None;
            return true;
        }
        false
    }

    /// Only fresh tiles from a currently recording local frame may be projected onto the game.
    pub fn placement(&self) -> Option<&Placement> {
        self.placement.as_ref()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn seconds(&self) -> Option<f64> {
        self.samples.back().map(|sample| sample.seconds)
    }

    /// The round's lines, oldest first.
    pub fn samples(&self) -> &VecDeque<Sample> {
        &self.samples
    }

    /// Operators of the current round, highest damage first.
    pub fn rows(&self) -> Vec<Row> {
        let Some(last) = self.samples.back() else {
            return Vec::new();
        };
        let at = self.samples.len() - 1;
        let sum: f64 = last.damage.values().sum();
        let rates = self
            .latest_event()
            .is_none_or(|event| !event.gap() && self.gaps.is_empty());
        let mut rows: Vec<Row> = last
            .damage
            .iter()
            .map(|(key, &damage)| Row {
                key: key.clone(),
                estimated: last.estimated,
                damage,
                share: if sum > 0.0 { damage / sum } else { 0.0 },
                dps: if rates {
                    rate(&self.samples, at, |sample| total(&sample.damage, key))
                } else {
                    None
                },
                hps: if rates {
                    rate(&self.samples, at, |sample| total(&sample.healing, key))
                } else {
                    None
                },
            })
            .collect();
        rows.sort_by(|a, b| b.damage.total_cmp(&a.damage));
        rows
    }
}

/// Follows a capture file that the collector appends to and flushes line by line.
pub struct Tail {
    file: File,
    pending: Vec<u8>,
}

impl Tail {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: File::open(path)?,
            pending: Vec::new(),
        })
    }

    /// Feeds every newly completed line to the board; a trailing partial line waits for its
    /// newline. Lines that do not parse are skipped.
    pub fn poll(&mut self, board: &mut Board, now: Instant) -> io::Result<()> {
        self.file.read_to_end(&mut self.pending)?;
        let Some(end) = self.pending.iter().rposition(|&b| b == b'\n') else {
            return Ok(());
        };
        for line in self.pending[..end].split(|&b| b == b'\n') {
            if let Ok(entry) = serde_json::from_slice::<Entry>(line) {
                board.observe(entry, now);
            }
        }
        self.pending.drain(..=end);
        Ok(())
    }
}

/// The collector names its capture `<epoch_nanos>-<collector pid>.jsonl`. Files from earlier runs
/// that reused the PID are skipped through `not_before` (epoch nanoseconds).
pub fn find_capture(
    dir: &Path,
    collector_pid: u32,
    not_before: u128,
) -> io::Result<Option<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        entries => entries?,
    };
    let suffix = format!("-{collector_pid}.jsonl");
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let started = name
            .to_str()
            .and_then(|name| name.strip_suffix(&suffix))
            .filter(|nanos| !nanos.is_empty() && nanos.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|nanos| nanos.parse::<u128>().ok());
        if started.is_some_and(|started| started >= not_before) {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

#[cfg(test)]
pub mod fixture {
    use super::*;

    pub const KEY: &str = "char_4169_caledo";

    pub fn event(sequence: u64, marker: u64, phase: Phase) -> Event {
        Event {
            stream_id: 1,
            sequence,
            round_marker: marker,
            phase,
            estimated: false,
        }
    }

    /// A v3 wire row including the true cumulative counters and a visibly different tile at
    /// each poll. Even a malformed board on an ended row must not put a label back onscreen.
    pub fn frame(event: Event, seconds: f64, damage: f64) -> serde_json::Value {
        serde_json::json!({
            "schema_version": SCHEMA_VERSION,
            "source_layout": "windows-pc-2.8.01",
            "capture_id": "1-7",
            "stream_id": event.stream_id,
            "sequence": event.sequence,
            "round_marker": event.round_marker,
            "frame": event.sequence,
            "ended": event.phase == Phase::Settling,
            "estimated": event.estimated,
            "counters_carried_forward": false,
            "game_seconds": seconds,
            "operators": {(KEY): {"physical": damage, "arts": 0, "true_damage": 0, "elemental": 0, "healing": damage / 4.0}},
            "board": {"level": "test", "width": 55, "height": 36,
                      "units": [{"key": KEY, "col": event.sequence % 55, "row": 30, "height": 0}]}
        })
    }

    pub fn observe(board: &mut Board, event: Event, seconds: f64, damage: f64, now: Instant) {
        board.observe(
            serde_json::from_value(frame(event, seconds, damage)).unwrap(),
            now,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{fixture::*, *};
    use std::io::Write;

    fn live(sequence: u64, marker: u64) -> Event {
        event(sequence, marker, Phase::Capturing)
    }

    fn totals(board: &Board) -> Vec<f64> {
        board.rows().iter().map(|row| row.damage).collect()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("adc-overlay-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn waits_for_the_newline_before_reading_a_partial_line() {
        let dir = scratch("partial");
        let path = dir.join("1-7.jsonl");
        let first = frame(live(1, 1), 1.0, 100.0);
        let second = frame(live(2, 1), 2.0, 300.0).to_string();
        let (head, rest) = second.split_at(40);
        let mut writer = File::create(&path).unwrap();
        write!(writer, "{first}\n{head}").unwrap();
        let mut tail = Tail::open(&path).unwrap();
        let mut board = Board::new(None);

        let now = Instant::now();
        tail.poll(&mut board, now).unwrap();
        assert_eq!(board.rows()[0].damage, 100.0);

        writeln!(writer, "{rest}").unwrap();
        tail.poll(&mut board, now).unwrap();
        assert_eq!(board.rows()[0].damage, 300.0);
        assert_eq!(board.seconds(), Some(2.0));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn streams_and_markers_replace_totals_and_never_rewind() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(100, 50), 1.0, 100.0, now);
        observe(&mut board, live(101, 50), 2.0, 300.0, now);
        assert_eq!(totals(&board), [300.0]);
        observe(&mut board, live(102, 51), 0.5, 50.0, now);
        let next = Event {
            stream_id: 2,
            ..live(1, 1)
        };
        observe(&mut board, next, 0.0, 7.0, now);
        observe(&mut board, live(103, 52), 0.5, 900.0, now);
        board.follow(event(104, 0, Phase::Spectating), now);
        board.follow(event(105, 53, Phase::Starting), now);
        assert_eq!(totals(&board), [7.0]);
        assert_eq!(board.rows()[0].key, KEY);
        assert_eq!(board.latest_event(), Some(next));
        assert!(board.placement().is_some());
    }

    #[test]
    fn recent_dps_spans_at_least_five_game_seconds() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 1), 0.0, 0.0, now);
        observe(&mut board, live(2, 1), 0.5, 50.0, now);
        assert_eq!(board.rows()[0].dps, None);
        for second in 1..=10 {
            let t = second as f64;
            observe(
                &mut board,
                live(2 + second, 1),
                t,
                100.0 * (t - 5.0).max(0.0),
                now,
            );
        }
        let row = &board.rows()[0];
        assert_eq!((row.dps, row.hps), (Some(100.0), Some(25.0)));
    }

    #[test]
    fn rejects_other_schemas_and_missing_v3_provenance() {
        let mut board = Board::new(None);
        let mut value = frame(live(1, 1), 1.0, 100.0);
        value["schema_version"] = (SCHEMA_VERSION - 1).into();
        board.observe(
            serde_json::from_value(value.clone()).unwrap(),
            Instant::now(),
        );
        assert!(board.is_empty());
        value["schema_version"] = SCHEMA_VERSION.into();
        for required in ["estimated", "sequence"] {
            let mut incomplete = value.clone();
            incomplete.as_object_mut().unwrap().remove(required);
            assert!(serde_json::from_value::<Entry>(incomplete).is_err());
        }
        board.observe(serde_json::from_value(value).unwrap(), Instant::now());
        assert_eq!(totals(&board), [100.0]);
    }

    #[test]
    fn preload_and_nonparticipating_rounds_do_not_clear_the_last_result() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 2), 30.0, 500.0, now);
        for (i, phase) in [
            Phase::Preparing,
            Phase::Starting,
            Phase::Spectating,
            Phase::Preparing,
            Phase::Starting,
        ]
        .into_iter()
        .enumerate()
        {
            board.follow(event(2 + i as u64, 0, phase), now);
            assert_eq!(totals(&board), [500.0]);
            assert!(board.placement().is_none());
        }
        assert!(!board.expire(now + Duration::from_secs(3600)));
        board.follow(event(7, 3, Phase::Starting), now);
        assert!(board.is_empty());
        assert_eq!(board.seconds(), None);
        observe(&mut board, live(2, 2), 31.0, 800.0, now);
        assert!(board.is_empty());
        observe(&mut board, live(8, 3), 2.0, 40.0, now);
        assert_eq!(totals(&board), [40.0]);
    }

    #[test]
    fn file_first_new_round_is_not_closed_by_the_same_rounds_start_or_capture() {
        let now = Instant::now();
        let keep = Duration::from_secs(10);
        for phase in [Phase::Starting, Phase::Capturing] {
            let mut board = Board::new(Some(keep));
            observe(&mut board, live(1, 7), 5.0, 800.0, now);
            board.follow(event(2, 0, Phase::Preparing), now);
            observe(&mut board, live(4, 8), 1.0, 60.0, now);
            board.follow(event(3, 8, phase), now);
            board.follow(live(4, 8), now);
            assert_eq!(totals(&board), [60.0]);
            assert!(board.placement().is_some());
            observe(&mut board, live(5, 8), 2.0, 100.0, now);
            assert_eq!(board.rows()[0].dps, Some(40.0));
            assert!(!board.expire(now + keep));
        }
    }

    #[test]
    fn rechecking_pause_and_other_gaps_hide_tiles_until_fresh_data() {
        let now = Instant::now();
        for phase in [
            Phase::Rechecking,
            Phase::Paused,
            Phase::Waiting,
            Phase::Preparing,
            Phase::Starting,
            Phase::Spectating,
            Phase::Uncertain,
            Phase::Restarting,
            Phase::Loading,
        ] {
            let mut board = Board::new(Some(Duration::from_secs(10)));
            observe(&mut board, live(1, 7), 1.0, 50.0, now);
            observe(&mut board, live(2, 7), 2.0, 90.0, now);
            assert_eq!(board.rows()[0].dps, Some(40.0));
            board.follow(event(3, 0, phase), now);
            assert!(board.placement().is_none());
            assert_eq!(totals(&board), [90.0]);
            assert_eq!(board.rows()[0].dps, None);
            if matches!(phase, Phase::Rechecking | Phase::Paused) {
                assert!(!board.expire(now + Duration::from_secs(30)));
            }
            board.follow(live(4, 7), now);
            assert!(board.placement().is_none());
            observe(&mut board, live(4, 7), 3.0, 150.0, now);
            assert_eq!(board.placement().unwrap().units[0].col, 4);
            assert_eq!(board.rows()[0].dps, None);
        }
    }

    #[test]
    fn a_missing_board_or_settlement_never_reuses_old_tiles() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 7), 1.0, 10.0, now);
        let mut without_tiles = frame(live(2, 7), 2.0, 15.0);
        without_tiles.as_object_mut().unwrap().remove("board");
        board.observe(serde_json::from_value(without_tiles).unwrap(), now);
        assert!(board.placement().is_none());
        observe(&mut board, live(3, 7), 3.0, 20.0, now);
        assert_eq!(board.placement().unwrap().units[0].col, 3);
        observe(&mut board, event(4, 7, Phase::Settling), 4.0, 22.0, now);
        assert!(board.placement().is_none());
        assert_eq!(totals(&board), [22.0]);
    }

    #[test]
    fn a_settlement_correction_updates_held_totals_without_labels_or_a_new_timeout() {
        let now = Instant::now();
        let keep = Duration::from_secs(30);
        for file_first in [false, true] {
            let mut board = Board::new(None);
            observe(&mut board, live(1, 9), 28.0, 500.0, now);
            let end = event(2, 9, Phase::Settling);
            let correction = event(3, 9, Phase::Settling);
            if file_first {
                observe(&mut board, end, 29.0, 510.0, now);
                observe(&mut board, correction, 29.0, 480.0, now);
            }
            board.follow(end, now);
            board.follow(event(4, 0, Phase::Preparing), now + Duration::from_secs(3));
            board.follow(event(5, 0, Phase::Spectating), now + Duration::from_secs(4));
            if !file_first {
                observe(&mut board, end, 29.0, 510.0, now + Duration::from_secs(5));
                observe(
                    &mut board,
                    correction,
                    29.0,
                    480.0,
                    now + Duration::from_secs(6),
                );
            }
            // Neither an older correction nor a duplicate can undo the latest total.
            observe(&mut board, end, 29.0, 510.0, now + Duration::from_secs(7));
            assert_eq!(totals(&board), [480.0]);
            assert!(board.placement().is_none());
            board.set_keep(Some(keep));
            assert!(!board.expire(now + keep - Duration::from_millis(1)));
            assert!(board.expire(now + keep));
            assert!(board.is_empty());
            observe(
                &mut board,
                event(6, 9, Phase::Settling),
                30.0,
                520.0,
                now + keep,
            );
            assert!(board.is_empty());
            assert!(!board.expire(now + keep));
        }
    }

    #[test]
    fn a_late_local_result_with_no_start_event_is_visible_while_spectating() {
        let now = Instant::now();
        let keep = Duration::from_secs(10);
        let mut board = Board::new(Some(keep));
        board.follow(event(5, 0, Phase::Spectating), now);
        observe(&mut board, live(2, 7), 4.0, 60.0, now);
        observe(&mut board, event(3, 7, Phase::Settling), 5.0, 70.0, now);
        assert_eq!(totals(&board), [70.0]);
        assert!(board.placement().is_none());
        assert!(board.expire(now + keep));
    }

    #[test]
    fn the_same_local_round_can_resume_even_after_its_retained_rows_expired() {
        let now = Instant::now();
        let keep = Duration::from_secs(10);
        for file_first in [false, true] {
            let mut board = Board::new(Some(keep));
            observe(&mut board, live(1, 7), 1.0, 40.0, now);
            observe(&mut board, live(2, 7), 2.0, 90.0, now);
            board.follow(event(4, 0, Phase::Spectating), now);
            board.follow(event(5, 0, Phase::Starting), now + Duration::from_secs(4));
            assert!(board.expire(now + keep));
            let resume = Event {
                estimated: true,
                ..live(8, 7)
            };
            if file_first {
                observe(&mut board, resume, 4.0, 200.0, now + keep);
                board.follow(resume, now + keep);
            } else {
                board.follow(resume, now + keep);
                observe(&mut board, live(3, 7), 2.5, 110.0, now + keep);
                assert!(board.is_empty());
                assert!(board.placement().is_none());
                observe(&mut board, resume, 4.0, 200.0, now + keep);
            }
            assert_eq!(totals(&board), [200.0]);
            assert!(board.estimated() && board.rows()[0].estimated);
            assert!(board.rows()[0].dps.is_none());
            assert_eq!(board.placement().unwrap().units[0].col, 8);
            observe(
                &mut board,
                Event {
                    sequence: 9,
                    ..resume
                },
                5.0,
                240.0,
                now + keep,
            );
            assert_eq!(board.rows()[0].dps, Some(40.0));
            assert!(!board.expire(now + keep * 2));
        }
    }

    #[test]
    fn independently_batched_pipe_and_file_never_bridge_a_missing_observation() {
        let now = Instant::now();
        for events_first in [false, true] {
            let mut board = Board::new(None);
            let pipe = |board: &mut Board| {
                for ev in [
                    live(1, 7),
                    event(3, 0, Phase::Rechecking),
                    live(4, 7),
                    event(6, 0, Phase::Paused),
                    live(7, 7),
                ] {
                    board.follow(ev, now);
                }
            };
            if events_first {
                pipe(&mut board);
            }
            for (seq, seconds, damage) in [
                (1, 1., 40.),
                (2, 2., 90.),
                (4, 3., 150.),
                (5, 4., 200.),
                (7, 5., 400.),
                (8, 6., 425.),
            ] {
                observe(&mut board, live(seq, 7), seconds, damage, now);
            }
            if !events_first {
                pipe(&mut board);
            }
            assert_eq!(totals(&board), [425.0]);
            assert_eq!(board.rows()[0].dps, Some(25.0));
            assert_eq!(board.samples().front().unwrap().seconds, 5.0);
            assert_eq!(board.placement().unwrap().units[0].col, 8);
        }
    }

    #[test]
    fn two_inactive_events_still_cut_two_gaps_when_their_intervening_start_is_missing() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, live(1, 7), 0.0, 0.0, now);
        board.follow(event(2, 0, Phase::Spectating), now);
        board.follow(event(5, 0, Phase::Rechecking), now);
        observe(&mut board, live(3, 7), 1.0, 25.0, now);
        observe(&mut board, live(4, 7), 2.0, 50.0, now);
        observe(&mut board, live(6, 7), 3.0, 150.0, now);
        assert_eq!(totals(&board), [150.0]);
        assert_eq!(board.rows()[0].dps, None);
        observe(&mut board, live(7, 7), 4.0, 180.0, now);
        assert_eq!(board.rows()[0].dps, Some(30.0));
    }

    #[test]
    fn a_long_pipe_backlog_preserves_totals_and_recovers_measurable_rates() {
        let now = Instant::now();
        let mut board = Board::new(None);
        let last = 2 * (MAX_PENDING_GAPS as u64 + 8) + 1;
        for seq in (2..last).step_by(2) {
            board.follow(event(seq, 0, Phase::Rechecking), now);
            board.follow(live(seq + 1, 4), now);
        }
        observe(&mut board, live(1, 4), 0.0, 25.0, now);
        observe(&mut board, live(3, 4), 1.0, 75.0, now);
        assert_eq!(totals(&board), [75.0]);
        assert_eq!(board.rows()[0].dps, None);
        observe(&mut board, live(last, 4), 2.0, 200.0, now);
        assert_eq!(board.rows()[0].dps, None);
        observe(&mut board, live(last + 1, 4), 3.0, 222.0, now);
        assert_eq!(board.rows()[0].dps, Some(22.0));
    }

    #[test]
    fn another_clock_gap_breaks_rates_even_if_the_round_was_already_estimated() {
        let now = Instant::now();
        let mut board = Board::new(None);
        let est = |sequence| Event {
            estimated: true,
            ..live(sequence, 7)
        };
        observe(&mut board, est(1), 1.0, 20.0, now);
        observe(&mut board, est(2), 2.0, 40.0, now);
        assert_eq!(board.rows()[0].dps, Some(20.0));
        let resumed = 2.0 + MAX_SAMPLE_GAP_SECONDS + 0.1;
        observe(&mut board, est(3), resumed, 115.0, now);
        assert_eq!(board.rows()[0].dps, None);
        assert_eq!(board.samples().front().unwrap().seconds, resumed);
        observe(&mut board, est(4), resumed + 1.0, 155.0, now);
        assert_eq!(board.rows()[0].dps, Some(40.0));
    }

    #[test]
    fn finds_only_this_collectors_capture_from_this_run() {
        let dir = scratch("find");
        for name in ["100-7.jsonl", "500-77.jsonl", "500-8.jsonl", "x500-7.jsonl"] {
            File::create(dir.join(name)).unwrap();
        }
        assert_eq!(find_capture(&dir, 7, 200).unwrap(), None);

        File::create(dir.join("500-7.jsonl")).unwrap();
        assert_eq!(
            find_capture(&dir, 7, 200).unwrap(),
            Some(dir.join("500-7.jsonl"))
        );
        assert_eq!(find_capture(&dir.join("missing"), 7, 0).unwrap(), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
