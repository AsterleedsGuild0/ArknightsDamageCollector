//! Reads collector JSONL v2 captures. Each line is a cumulative snapshot: the newest line of a
//! `(capture_id, stream_id, round_marker)` group is the round's damage, so lines are never summed.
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

#[derive(Deserialize)]
struct Entry {
    schema_version: u32,
    capture_id: String,
    stream_id: u64,
    round_marker: u64,
    game_seconds: f64,
    operators: BTreeMap<String, Counters>,
    #[serde(default)]
    board: Option<Placement>,
}

/// The battle map and the tiles the player's deployed operators stand on (`board` in JSONL v2).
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
    pub damage: f64,
    /// Of the round's damage by all operators.
    pub share: f64,
    pub dps: Option<f64>,
    pub hps: Option<f64>,
}

pub type Totals = BTreeMap<String, f64>;

/// One line of the round: cumulative damage and healing per operator at a game time.
pub struct Sample {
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

/// Garrison protocol alternates battles with preparation, which includes events between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Preparation,
    Battle,
}

impl Phase {
    /// The phase a collector status line reports (`Status::message` in `src/main.rs`; change
    /// both together). Other lines, such as a frame that failed validation, report none.
    pub fn of(line: &str) -> Option<Self> {
        match line {
            "Waiting for the next battle to start." => Some(Self::Preparation),
            "Battle started; waiting for operator counters."
            | "Capturing validated damage frames." => Some(Self::Battle),
            _ => None,
        }
    }
}

/// The damage on the widgets: the current round's, or the last battle's until the next battle
/// starts or, with `keep`, until that long after it ended.
pub struct Board {
    round: Option<(String, u64, u64)>,
    samples: VecDeque<Sample>,
    /// The round left the widgets; its later lines stay off them.
    closed: bool,
    keep: Option<Duration>,
    phase: Option<Phase>,
    /// When the last battle ended, while its damage is still shown.
    ended: Option<Instant>,
    /// Where the operators stood in the round's newest line.
    placement: Option<Placement>,
}

impl Board {
    pub fn new(keep: Option<Duration>) -> Self {
        Self {
            round: None,
            samples: VecDeque::new(),
            closed: false,
            keep,
            phase: None,
            ended: None,
            placement: None,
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

    fn observe(&mut self, entry: Entry) {
        if entry.schema_version != 2 {
            return;
        }
        let round = (entry.capture_id, entry.stream_id, entry.round_marker);
        if self.round.as_ref() != Some(&round) {
            self.round = Some(round);
            self.samples.clear();
            self.closed = false;
        } else if self.closed {
            return;
        }
        let (mut damage, mut healing) = (Totals::new(), Totals::new());
        for (key, c) in entry.operators {
            damage.insert(
                key.clone(),
                c.physical + c.arts + c.true_damage + c.elemental,
            );
            healing.insert(key, c.healing);
        }
        self.placement = entry.board;
        self.push(Sample {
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

    /// Follows the collector's phase: a battle starting clears the last battle's damage, and a
    /// battle ending starts the time its damage stays.
    pub fn follow(&mut self, phase: Phase, now: Instant) {
        match (self.phase.replace(phase), phase) {
            (Some(Phase::Preparation), Phase::Battle) => self.close(),
            (Some(Phase::Battle), Phase::Preparation) => self.ended = Some(now),
            _ => {}
        }
    }

    /// Clears the last battle's damage once its time is up; returns whether it did.
    pub fn expire(&mut self, now: Instant) -> bool {
        match (self.ended, self.keep) {
            (Some(ended), Some(keep)) if now >= ended + keep => {
                self.close();
                true
            }
            _ => false,
        }
    }

    fn close(&mut self) {
        self.samples.clear();
        self.closed = true;
        self.ended = None;
        self.placement = None;
    }

    /// Where the operators stand, while a battle runs.
    pub fn placement(&self) -> Option<&Placement> {
        self.placement
            .as_ref()
            .filter(|_| self.phase == Some(Phase::Battle))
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
        let mut rows: Vec<Row> = last
            .damage
            .iter()
            .map(|(key, &damage)| Row {
                key: key.clone(),
                damage,
                share: if sum > 0.0 { damage / sum } else { 0.0 },
                dps: rate(&self.samples, at, |sample| total(&sample.damage, key)),
                hps: rate(&self.samples, at, |sample| total(&sample.healing, key)),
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
    pub fn poll(&mut self, board: &mut Board) -> io::Result<()> {
        self.file.read_to_end(&mut self.pending)?;
        let Some(end) = self.pending.iter().rposition(|&b| b == b'\n') else {
            return Ok(());
        };
        for line in self.pending[..end].split(|&b| b == b'\n') {
            if let Ok(entry) = serde_json::from_slice::<Entry>(line) {
                board.observe(entry);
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
mod tests {
    use super::*;
    use std::io::Write;

    /// Caledo heals a quarter of the damage she deals.
    fn line(marker: u64, seconds: f64, caledo: f64) -> String {
        let healing = caledo / 4.0;
        format!(
            r#"{{"schema_version":2,"source_layout":"windows-pc-2.8.01","capture_id":"1-7","stream_id":1,"counters_carried_forward":false,"round_marker":{marker},"frame":1,"game_seconds":{seconds},"ended":false,"operators":{{"char_4169_caledo":{{"physical":{caledo},"arts":0.0,"true_damage":0.0,"elemental":0.0,"healing":{healing}}}}}}}"#
        )
    }

    fn observe(board: &mut Board, text: &str) {
        board.observe(serde_json::from_str(text).unwrap());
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
        let (first, second) = (line(1, 1.0, 100.0), line(1, 2.0, 300.0));
        let (head, rest) = second.split_at(40);
        let mut writer = File::create(&path).unwrap();
        write!(writer, "{first}\n{head}").unwrap();
        let mut tail = Tail::open(&path).unwrap();
        let mut board = Board::new(None);

        tail.poll(&mut board).unwrap();
        assert_eq!(board.rows()[0].damage, 100.0);

        writeln!(writer, "{rest}").unwrap();
        tail.poll(&mut board).unwrap();
        assert_eq!(board.rows()[0].damage, 300.0);
        assert_eq!(board.seconds(), Some(2.0));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_round_replaces_totals_instead_of_adding_to_them() {
        let mut board = Board::new(None);
        observe(&mut board, &line(1, 1.0, 100.0));
        observe(&mut board, &line(1, 2.0, 300.0));
        assert_eq!(board.rows()[0].damage, 300.0);
        assert_eq!(board.rows()[0].key, "char_4169_caledo");

        observe(&mut board, &line(3, 0.5, 50.0));
        assert_eq!(board.rows()[0].damage, 50.0);
        assert_eq!(board.seconds(), Some(0.5));
    }

    #[test]
    fn recent_dps_spans_at_least_five_game_seconds() {
        let mut board = Board::new(None);
        observe(&mut board, &line(1, 0.0, 0.0));
        observe(&mut board, &line(1, 0.5, 50.0));
        assert_eq!(board.rows()[0].dps, None);

        for second in 1..=10 {
            let t = f64::from(second);
            observe(
                &mut board,
                &line(1, t, if second <= 5 { 0.0 } else { 100.0 * (t - 5.0) }),
            );
        }
        // Baseline is t=5 (total 0): 500 damage and 125 healing over 5 s.
        let row = &board.rows()[0];
        assert_eq!((row.dps, row.hps), (Some(100.0), Some(25.0)));
    }

    #[test]
    fn skips_lines_of_another_schema_version() {
        let mut board = Board::new(None);
        observe(
            &mut board,
            &line(1, 1.0, 100.0).replace(r#""schema_version":2"#, r#""schema_version":1"#),
        );
        assert!(board.is_empty());
        observe(&mut board, &line(1, 2.0, 300.0));
        assert_eq!(totals(&board), [300.0]);
    }

    #[test]
    fn a_new_keep_counts_from_when_the_last_battle_ended() {
        let start = Instant::now();
        let mut board = Board::new(None);
        board.follow(Phase::Battle, start);
        observe(&mut board, &line(1, 30.0, 500.0));
        board.follow(Phase::Preparation, start);
        board.set_keep(Some(Duration::from_secs(30)));
        assert!(!board.expire(start + Duration::from_secs(29)));
        assert!(board.expire(start + Duration::from_secs(30)));
        assert!(board.is_empty());
    }

    #[test]
    fn operators_are_placed_only_while_a_battle_runs() {
        let start = Instant::now();
        let mut value: serde_json::Value = serde_json::from_str(&line(1, 3.0, 50.0)).unwrap();
        value["board"] = serde_json::json!({
            "level": "Activities/ACT3AUTOCHESS/level_act3autochess_m01",
            "width": 55,
            "height": 36,
            "units": [{"key": "char_4169_caledo", "col": 4, "row": 30, "height": 0}]
        });
        let mut board = Board::new(None);
        board.follow(Phase::Battle, start);
        observe(&mut board, &value.to_string());
        let units = &board.placement().unwrap().units;
        assert_eq!((units[0].col, units[0].row), (4, 30));
        // A line without a board, such as one from preparation, takes the operators off.
        observe(&mut board, &line(1, 4.0, 60.0));
        assert!(board.placement().is_none());
        observe(&mut board, &value.to_string());
        board.follow(Phase::Preparation, start);
        assert!(board.placement().is_none());
    }

    #[test]
    fn keeps_the_last_battle_until_the_next_battle_starts() {
        let start = Instant::now();
        let mut board = Board::new(None);
        board.follow(Phase::Preparation, start);
        board.follow(Phase::Battle, start);
        observe(&mut board, &line(1, 30.0, 500.0));
        board.follow(Phase::Preparation, start);
        // Events between battles report preparation again; nothing expires without `keep`.
        board.follow(Phase::Preparation, start + Duration::from_secs(60));
        assert!(!board.expire(start + Duration::from_secs(3600)));
        assert_eq!(totals(&board), [500.0]);

        board.follow(Phase::Battle, start + Duration::from_secs(3601));
        assert!(board.rows().is_empty());
        assert_eq!(board.seconds(), None);
        observe(&mut board, &line(3, 9.0, 40.0));
        assert_eq!(totals(&board), [40.0]);
    }

    #[test]
    fn clears_the_last_battle_once_its_time_after_the_battle_is_up() {
        let start = Instant::now();
        let keep = Duration::from_secs(30);
        let mut board = Board::new(Some(keep));
        board.follow(Phase::Battle, start);
        observe(&mut board, &line(1, 30.0, 500.0));
        // A battle with no new frames is still running: its damage does not expire.
        assert!(!board.expire(start + Duration::from_secs(600)));

        let end = start + Duration::from_secs(600);
        board.follow(Phase::Preparation, end);
        assert!(!board.expire(end + keep - Duration::from_millis(1)));
        assert_eq!(totals(&board), [500.0]);
        assert!(board.expire(end + keep));
        assert!(board.rows().is_empty());
        // A late line of the cleared round stays off the panel; the next round shows at once.
        observe(&mut board, &line(1, 31.0, 520.0));
        assert!(board.rows().is_empty());
        observe(&mut board, &line(3, 9.0, 40.0));
        assert_eq!(totals(&board), [40.0]);
    }

    #[test]
    fn a_new_battle_cancels_the_time_left_for_the_last_one() {
        let start = Instant::now();
        let keep = Duration::from_secs(30);
        let mut board = Board::new(Some(keep));
        board.follow(Phase::Battle, start);
        observe(&mut board, &line(1, 30.0, 500.0));
        board.follow(Phase::Preparation, start);
        board.follow(Phase::Battle, start + Duration::from_secs(10));
        assert!(board.rows().is_empty());
        observe(&mut board, &line(3, 9.0, 40.0));
        assert!(!board.expire(start + keep));
        assert_eq!(totals(&board), [40.0]);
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
