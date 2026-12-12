//! Reads collector JSONL v2 captures. Each line is a cumulative snapshot: the newest line of a
//! `(capture_id, stream_id, round_marker)` group is the round's damage, so lines are never summed.
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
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
    #[serde(default)]
    ended: bool,
    #[serde(default)]
    counters_carried_forward: bool,
    operators: BTreeMap<String, Counters>,
    #[serde(default)]
    board: Option<Placement>,
}

/// The battle map and the tiles the player's deployed operators stand on (`board` in JSONL v2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub level: String,
    pub width: u32,
    pub height: u32,
    pub units: Vec<UnitTile>,
}

/// An operator's tile: `col` from the left and `row` from the top, and its height type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnitTile {
    pub key: String,
    pub col: u32,
    pub row: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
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
    pub average_dps: Option<f64>,
    pub dps: Option<f64>,
    pub healing: f64,
    /// Of the round's healing by all operators.
    pub healing_share: f64,
    pub average_hps: Option<f64>,
    pub hps: Option<f64>,
    pub physical: f64,
    pub arts: f64,
    pub true_damage: f64,
    pub elemental: f64,
}

pub type Totals = BTreeMap<String, f64>;

/// One line of the round: cumulative damage and healing per operator at a game time.
#[derive(Clone)]
pub struct Sample {
    pub seconds: f64,
    pub damage: Totals,
    pub healing: Totals,
}

/// Start at the nearest baseline at least five game seconds old, or the
/// oldest continuous observation. Newly deployed operators need a baseline.
pub fn rate_for(
    samples: &VecDeque<Sample>,
    at: usize,
    key: Option<&str>,
    healing: bool,
) -> Option<f64> {
    let now = &samples[at];
    let mut base = now;
    for earlier in samples.range(..at).rev() {
        if !(0.0..=WINDOW).contains(&(base.seconds - earlier.seconds)) {
            break;
        }
        base = earlier;
        if now.seconds - base.seconds >= WINDOW {
            break;
        }
    }
    let span = now.seconds - base.seconds;
    if span < 1.0 {
        return None;
    }
    let value = |s: &Sample| {
        let values = if healing { &s.healing } else { &s.damage };
        match key {
            Some(id) => values.get(id).copied(),
            None if values.keys().eq(now.damage.keys()) => Some(values.values().sum::<f64>()),
            None => None,
        }
    };
    let difference = value(now)? - value(base)?;
    (difference >= 0.0).then_some(difference / span)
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

pub const MULTIPLE_GAMES: &str = "Multiple game clients detected; not selecting one.";
const LOADING: &str = "Waiting for a battle with operator counters.";
const PREPARING: &str = "Waiting for the next battle to start.";
const CAPTURING: &str = "Capturing validated damage frames.";
const WAITING_COUNTERS: &str = "Battle started; waiting for operator counters.";

impl Phase {
    /// The phase a collector status line reports (`Status::message` in `src/main.rs`; change
    /// both together). Other lines, such as a frame that failed validation, report none.
    pub fn of(line: &str) -> Option<Self> {
        match line {
            PREPARING => Some(Self::Preparation),
            WAITING_COUNTERS | CAPTURING => Some(Self::Battle),
            _ => None,
        }
    }
}

/// The damage on the widgets: the current round's, or the last battle's until the next battle
/// starts or, with `keep`, until that long after it ended.
#[derive(Clone)]
pub struct Board {
    round: Option<(String, u64, u64)>,
    display_round: u64,
    samples: VecDeque<Sample>,
    latest_breakdown: BTreeMap<String, Counters>,
    round_ended: bool,
    carried_forward: bool,
    observed_at_ms: Option<f64>,
    /// The round left the widgets; its later lines stay off them.
    closed: bool,
    keep: Option<Duration>,
    phase: Option<Phase>,
    /// Empty ticks hide rates and placement even in an ongoing battle.
    suspended: bool,
    /// Loading or preparation separates the displayed totals from the next capture.
    retained: bool,
    /// Confirmed capture groups still ahead of Tail. Status and file reads are
    /// independent, and a single poll may cover several battles.
    unread_groups: usize,
    /// Retention belongs to the group present (or already flushed) at preparation.
    preparation_started: Option<Instant>,
    /// Where the operators stood in the round's newest line.
    placement: Option<Placement>,
}

impl Board {
    pub fn new(keep: Option<Duration>) -> Self {
        Self {
            round: None,
            display_round: 0,
            samples: VecDeque::new(),
            latest_breakdown: BTreeMap::new(),
            round_ended: false,
            carried_forward: false,
            observed_at_ms: None,
            closed: false,
            keep,
            phase: None,
            suspended: false,
            retained: false,
            unread_groups: 0,
            preparation_started: None,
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

    /// Whether the entry contributed a sample to the board.
    fn observe(&mut self, entry: Entry) -> bool {
        if entry.schema_version != 2 {
            return false;
        }
        let round = (entry.capture_id, entry.stream_id, entry.round_marker);
        let new_group = self.round.as_ref() != Some(&round);
        if new_group {
            // Markers can repeat across separate streams. Keep the dashboard
            // identity distinct without changing the JSONL marker.
            self.display_round = entry.round_marker.max(self.display_round.saturating_add(1));
            self.round = Some(round);
            self.samples.clear();
            // Consume one confirmation per distinct group, never per row.
            // A group ahead of the status pipe must not inherit the last deadline.
            if self.unread_groups > 0 {
                self.unread_groups -= 1;
            } else {
                self.closed = false;
                self.preparation_started = None;
                self.retained = false;
            }
        } else if self.is_empty() {
            // A correction to the last closed group cannot reopen it.
            return false;
        }
        if self.closed {
            return false;
        }
        if !self.suspended {
            self.retained = false;
        }
        let (mut damage, mut healing) = (Totals::new(), Totals::new());
        let mut breakdown = BTreeMap::new();
        for (key, c) in entry.operators {
            damage.insert(
                key.clone(),
                c.physical + c.arts + c.true_damage + c.elemental,
            );
            healing.insert(key.clone(), c.healing);
            breakdown.insert(key, c);
        }
        self.latest_breakdown = breakdown;
        self.round_ended = entry.ended;
        self.carried_forward = entry.counters_carried_forward;
        self.observed_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|since| since.as_millis() as f64);
        self.placement = entry.board;
        self.push(Sample {
            seconds: entry.game_seconds,
            damage,
            healing,
        });
        true
    }

    pub(crate) fn push(&mut self, sample: Sample) {
        let now = sample.seconds;
        if self.samples.back().is_some_and(|last| last.seconds == now) {
            self.samples.pop_back();
        }
        self.samples.push_back(sample);
        // Keep the newest sample at least HISTORY old as the oldest rate's baseline.
        while self.samples.len() > 2 && now - self.samples[1].seconds >= HISTORY {
            self.samples.pop_front();
        }
    }

    fn reported_status(raw: &str) -> Option<&'static str> {
        match raw {
            "Client or data layout unsupported; waiting for a different process." => Some("error"),
            "Waiting for the authorized read-only worker." => Some("starting"),
            "Waiting for the official Windows client." | MULTIPLE_GAMES => Some("waitingGame"),
            LOADING => Some("waitingBattle"),
            WAITING_COUNTERS => Some("waitingDamage"),
            "No validated frame at this tick; nothing was written." => Some("syncing"),
            PREPARING => Some("waitingBattle"),
            _ => None,
        }
    }

    /// Loading alone is not a confirmed round boundary. Keep it even if
    /// Starting arrives in the same poll and there is no new JSONL line yet.
    pub fn follow_status(&mut self, raw: &str, now: Instant) {
        if let Some(phase) = Phase::of(raw) {
            self.follow(phase, now);
        }
        if let Some(status) = Self::reported_status(raw) {
            self.suspended = true;
            self.retained |= matches!(
                status,
                "waitingGame" | "waitingBattle" | "starting" | "error"
            );
        } else if raw == CAPTURING {
            // The recorder flushes before Capturing. Loading/Preparing arm a
            // new confirmation even with older totals still on the screen.
            // Neither Starting alone nor repeated Capturing adds another group.
            if self.retained || (self.is_empty() && self.unread_groups == 0) {
                self.unread_groups = self.unread_groups.saturating_add(1);
                self.retained = false;
                self.closed = false;
            }
            self.suspended = false;
        }
    }

    fn is_retained(&self) -> bool {
        self.retained || self.unread_groups > 0
    }

    fn shows_live_figures(&self) -> bool {
        !self.suspended
            && !self.is_retained()
            && !self.round_ended
            && self.phase != Some(Phase::Preparation)
    }

    /// Only the group present at the transition into preparation should
    /// disappear when the next battle starts. Repeated statuses do not reset its timer.
    fn follow(&mut self, phase: Phase, now: Instant) {
        if self.phase.replace(phase) == Some(phase) {
            return;
        }
        match phase {
            Phase::Preparation if !self.is_empty() || self.unread_groups > 0 => {
                self.preparation_started = Some(now);
            }
            Phase::Battle if self.preparation_started.is_some() => self.close(),
            _ => {}
        }
    }

    /// Clears the last battle's damage once its time is up; returns whether it did.
    pub fn expire(&mut self, now: Instant) -> bool {
        match (self.preparation_started, self.keep) {
            (Some(ended), Some(keep)) if now >= ended + keep => {
                self.close();
                true
            }
            _ => false,
        }
    }

    fn close(&mut self) {
        self.samples.clear();
        self.latest_breakdown.clear();
        self.round_ended = false;
        self.carried_forward = false;
        self.observed_at_ms = None;
        self.closed = true;
        self.preparation_started = None;
        self.placement = None;
    }

    /// Keep presentation stable without losing battle boundaries on the live board.
    pub fn freeze(&self, phase: &str) -> Self {
        let mut board = self.clone();
        board.suspended = true;
        board.retained |= matches!(phase, "waitingGame" | "waitingBattle");
        board
    }

    pub fn live_phase(&self, raw: &str, has_game: bool) -> &'static str {
        if let Some(status) = Self::reported_status(raw) {
            return status;
        }
        match self.phase() {
            Some(Phase::Battle) => {
                if self.is_empty() || self.is_retained() && !self.is_round_ended() {
                    "waitingDamage"
                } else if self.is_round_ended() {
                    "ended"
                } else {
                    "live"
                }
            }
            Some(Phase::Preparation) => "waitingBattle",
            _ if self.is_empty() => {
                if has_game {
                    "waitingBattle"
                } else {
                    "waitingGame"
                }
            }
            _ => "live",
        }
    }

    pub fn phase(&self) -> Option<Phase> {
        self.phase
    }

    pub fn round_marker(&self) -> Option<u64> {
        self.round.as_ref().map(|_| self.display_round)
    }

    pub fn is_round_ended(&self) -> bool {
        self.round_ended
    }

    pub fn is_carried_forward(&self) -> bool {
        self.carried_forward
    }

    pub fn observed_at_ms(&self) -> Option<f64> {
        self.observed_at_ms
    }

    pub fn unit_copies(&self, key: &str) -> usize {
        self.placement().map_or(0, |placement| {
            placement
                .units
                .iter()
                .filter(|unit| unit.key == key)
                .count()
        })
    }

    pub fn total_damage(&self) -> f64 {
        self.samples
            .back()
            .map_or(0.0, |sample| sample.damage.values().sum())
    }

    pub fn total_healing(&self) -> f64 {
        self.samples
            .back()
            .map_or(0.0, |sample| sample.healing.values().sum())
    }

    pub fn average_dps(&self) -> Option<f64> {
        let seconds = self.seconds().filter(|&s| s > 0.0)?;
        Some((self.total_damage() / seconds).max(0.0))
    }

    fn recent_rate(&self, key: Option<&str>, healing: bool) -> Option<f64> {
        if !self.shows_live_figures() {
            return None;
        }
        let at = self.samples.len().checked_sub(1)?;
        rate_for(&self.samples, at, key, healing)
    }

    pub fn recent_dps(&self) -> Option<f64> {
        self.recent_rate(None, false)
    }

    pub fn average_hps(&self) -> Option<f64> {
        let seconds = self.seconds().filter(|&s| s > 0.0)?;
        Some((self.total_healing() / seconds).max(0.0))
    }

    pub fn recent_hps(&self) -> Option<f64> {
        self.recent_rate(None, true)
    }

    /// Where the operators stand, while a battle runs.
    pub fn placement(&self) -> Option<&Placement> {
        self.placement
            .as_ref()
            .filter(|_| self.phase == Some(Phase::Battle) && self.shows_live_figures())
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
        let seconds = (last.seconds > 0.0).then_some(last.seconds);
        let sum_damage: f64 = last.damage.values().sum();
        let sum_healing: f64 = last.healing.values().sum();
        let mut rows: Vec<Row> = last
            .damage
            .iter()
            .map(|(key, &damage)| {
                let healing = total(&last.healing, key).max(0.0);
                let damage = damage.max(0.0);
                let parts = self.latest_breakdown.get(key).copied().unwrap_or(Counters {
                    physical: damage,
                    arts: 0.0,
                    true_damage: 0.0,
                    elemental: 0.0,
                    healing,
                });
                Row {
                    key: key.clone(),
                    damage,
                    share: if sum_damage > 0.0 {
                        (damage / sum_damage).clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    average_dps: seconds.map(|s| (damage / s).max(0.0)),
                    dps: self.recent_rate(Some(key), false),
                    healing,
                    healing_share: if sum_healing > 0.0 {
                        (healing / sum_healing).clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    average_hps: seconds.map(|s| (healing / s).max(0.0)),
                    hps: self.recent_rate(Some(key), true),
                    physical: parts.physical.max(0.0),
                    arts: parts.arts.max(0.0),
                    true_damage: parts.true_damage.max(0.0),
                    elemental: parts.elemental.max(0.0),
                }
            })
            .collect();
        rows.sort_by(|a, b| b.damage.total_cmp(&a.damage));
        rows
    }
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireSnapshot {
    phase: &'static str,
    detail: Option<String>,
    revision: u64,
    observed_at: Option<f64>,
    game_seconds: Option<f64>,
    round: Option<u64>,
    group_state: Option<&'static str>,
    total: Option<f64>,
    average_dps: Option<f64>,
    recent_dps: Option<f64>,
    total_healing: Option<f64>,
    average_hps: Option<f64>,
    recent_hps: Option<f64>,
    rows: Vec<WireRow>,
    board: Option<Placement>,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireRow {
    id: String,
    name: String,
    total: f64,
    average_dps: Option<f64>,
    recent_dps: Option<f64>,
    healing: Option<f64>,
    average_hps: Option<f64>,
    recent_hps: Option<f64>,
    physical: f64,
    arts: f64,
    true_damage: f64,
    elemental: f64,
    share: f64,
}

/// Builds a `live <json>` line only when the displayed snapshot changes.
#[derive(Default)]
pub struct LiveOutput {
    last: Option<WireSnapshot>,
}

impl LiveOutput {
    pub fn next(
        &mut self,
        board: &Board,
        phase: &'static str,
        detail: Option<String>,
        operator_name: impl Fn(&str) -> String,
    ) -> Option<String> {
        let revision = self.last.as_ref().map_or(0, |last| last.revision);
        let mut payload = live_snapshot(board, phase, detail, revision, operator_name);
        if self.last.as_ref() == Some(&payload) {
            return None;
        }
        payload.revision += 1;
        let mut json = serde_json::to_string(&payload).expect("live snapshot serializes");
        // Compare with the original labels on later ticks, even when escaping
        // forces the wire representation to fall back to operator IDs.
        const MAX_JSON: usize = 256 * 1024 - b"live \n".len();
        if json.len() > MAX_JSON {
            let mut compact = payload.clone();
            for row in &mut compact.rows {
                row.name.clone_from(&row.id);
            }
            json = serde_json::to_string(&compact).expect("compact live snapshot serializes");
            // A large diagnostic or escaped ID can still exceed the GUI reader's limit.
            if json.len() > MAX_JSON {
                return None;
            }
        }
        self.last = Some(payload);
        Some(format!("live {json}"))
    }
}

fn live_snapshot(
    board: &Board,
    phase: &'static str,
    detail: Option<String>,
    revision: u64,
    operator_name: impl Fn(&str) -> String,
) -> WireSnapshot {
    let clean = |v: f64| if v.is_finite() { v.max(0.0) } else { 0.0 };
    let clean_opt = |v: Option<f64>| v.filter(|x| x.is_finite()).map(|x| x.max(0.0));
    let has_rows = !board.is_empty();
    let show_rates = phase == "live" && board.shows_live_figures();
    let group_state = if !has_rows {
        None
    } else if board.is_round_ended() {
        Some(if board.is_carried_forward() {
            "carriedForward"
        } else {
            "ended"
        })
    } else if board.phase() == Some(Phase::Battle)
        && !board.is_retained()
        && !matches!(phase, "waitingGame" | "waitingBattle")
    {
        Some("active")
    } else {
        Some("lastObserved")
    };
    let rows: Vec<WireRow> = board
        .rows()
        .into_iter()
        .filter(|row| row.key.starts_with("char_") && row.key.len() <= 256)
        .take(128)
        .map(|row| {
            let mut name = operator_name(&row.key);
            if name.is_empty() || name.len() > 1024 || name.chars().any(char::is_control) {
                name.clone_from(&row.key);
            }
            WireRow {
                id: row.key,
                name,
                total: clean(row.damage),
                average_dps: clean_opt(row.average_dps),
                recent_dps: if !show_rates {
                    None
                } else {
                    clean_opt(row.dps)
                },
                healing: Some(clean(row.healing)),
                average_hps: clean_opt(row.average_hps),
                recent_hps: if !show_rates {
                    None
                } else {
                    clean_opt(row.hps)
                },
                physical: clean(row.physical),
                arts: clean(row.arts),
                true_damage: clean(row.true_damage),
                elemental: clean(row.elemental),
                share: clean(row.share).min(1.0),
            }
        })
        .collect();
    let valid_board = board.placement().and_then(|placement| {
        if placement.level.is_empty()
            || placement.level.len() > 256
            || !(1..=256).contains(&placement.width)
            || !(1..=256).contains(&placement.height)
        {
            return None;
        }
        let units: Vec<UnitTile> = placement
            .units
            .iter()
            .filter(|unit| {
                unit.key.starts_with("char_")
                    && unit.key.len() <= 110
                    && unit.col < placement.width
                    && unit.row < placement.height
                    && unit.height <= 1
            })
            .take(128)
            .cloned()
            .collect();
        Some(Placement {
            level: placement.level.clone(),
            width: placement.width,
            height: placement.height,
            units,
        })
    });
    WireSnapshot {
        phase,
        detail,
        revision,
        observed_at: clean_opt(board.observed_at_ms()),
        game_seconds: clean_opt(board.seconds()),
        round: if has_rows { board.round_marker() } else { None },
        group_state,
        total: has_rows.then(|| clean(board.total_damage())),
        average_dps: clean_opt(board.average_dps()),
        recent_dps: if !show_rates {
            None
        } else {
            clean_opt(board.recent_dps())
        },
        total_healing: has_rows.then(|| clean(board.total_healing())),
        average_hps: clean_opt(board.average_hps()),
        recent_hps: if !show_rates {
            None
        } else {
            clean_opt(board.recent_hps())
        },
        rows,
        board: if show_rates { valid_board } else { None },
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
        let mut observed = false;
        for line in self.pending[..end].split(|&b| b == b'\n') {
            if let Ok(entry) = serde_json::from_slice::<Entry>(line) {
                observed |= board.observe(entry);
            }
        }
        // Capturing follows a flush, so any confirmations left after reading
        // the batch were resumes of the same group, not future battles.
        if observed {
            board.unread_groups = 0;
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
    fn live_rates_do_not_span_a_gap_and_resume_from_a_new_baseline() {
        let mut board = Board::new(None);
        observe(&mut board, &line(1, 1.0, 100.0));
        observe(&mut board, &line(1, 20.0, 500.0));
        assert_eq!((board.recent_dps(), board.rows()[0].hps), (None, None));
        observe(&mut board, &line(1, 21.0, 600.0));
        assert_eq!(
            (board.recent_dps(), board.recent_hps()),
            (Some(100.0), Some(25.0))
        );
        let later = line(1, 22.0, 700.0).replace("char_4169_caledo", "char_added");
        observe(&mut board, &later);
        assert_eq!((board.rows()[0].dps, board.recent_hps()), (None, None));
        observe(
            &mut board,
            &later.replace("\"stream_id\":1", "\"stream_id\":2"),
        );
        assert_eq!(board.round_marker(), Some(2));
        assert_eq!(board.samples().len(), 1);
    }

    #[test]
    fn long_multibyte_names_and_escaped_labels_cannot_break_the_live_stream() {
        let mut board = Board::new(None);
        let mut entry: Entry = serde_json::from_str(&line(1, 1.0, 100.0)).unwrap();
        for i in 1..128 {
            entry
                .operators
                .insert(format!("char_{i}"), Counters::default());
        }
        board.observe(entry);
        for name in ["中".repeat(342), "\\".repeat(1024)] {
            let mut output = LiveOutput::default();
            let wire = output.next(&board, "live", None, |_| name.clone()).unwrap();
            assert!(
                output
                    .next(&board, "live", None, |_| name.clone())
                    .is_none()
            );
            assert!(wire.len() < 256 * 1024);
            let json: serde_json::Value =
                serde_json::from_str(wire.strip_prefix("live ").unwrap()).unwrap();
            assert_eq!(json["rows"][0]["name"], "char_4169_caledo");
            assert_eq!(json["total"], 100.0);
        }
    }

    #[test]
    fn an_oversized_fallback_does_not_break_the_next_live_message() {
        let board = Board::new(None);
        let mut output = LiveOutput::default();
        assert!(
            output
                .next(&board, "error", Some("!".repeat(256 * 1024)), str::to_owned)
                .is_none()
        );
        let line = output
            .next(&board, "error", Some("retry".into()), str::to_owned)
            .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(line.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(json["revision"], 1);
        assert_eq!(json["detail"], "retry");
        assert!(
            output
                .next(&board, "error", Some("retry".into()), str::to_owned)
                .is_none()
        );
        assert!(
            output
                .next(&board, "error", Some("changed".into()), str::to_owned)
                .is_some()
        );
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

    #[test]
    fn pause_holds_the_view_but_resume_observes_a_battle_without_a_first_hit() {
        let mut board = Board::new(None);
        let now = Instant::now();
        board.follow(Phase::Battle, now);
        observe(&mut board, &line(1, 1.0, 100.0));
        let frozen = board.freeze("live");
        for line in [PREPARING, WAITING_COUNTERS] {
            board.follow_status(line, now);
        }
        assert_eq!(frozen.total_damage(), 100.0);
        assert_eq!(
            live_snapshot(&frozen, "paused", None, 1, str::to_owned).group_state,
            Some("active")
        );
        assert!(board.is_empty());
        assert_eq!(board.live_phase(WAITING_COUNTERS, true), "waitingDamage");
        observe(&mut board, &line(2, 1.0, 5.0));
        assert_eq!(board.total_damage(), 5.0);
    }

    #[test]
    fn loading_then_starting_without_preparation_keeps_old_totals_inactive() {
        let now = Instant::now();
        let mut board = Board::new(None);
        let status = |board: &mut Board, line| {
            board.follow_status(line, now);
            board.live_phase(line, true)
        };
        status(&mut board, CAPTURING);
        observe(&mut board, &line(1, 6.0, 600.0));
        let loading_phase = status(&mut board, LOADING);
        let frozen = board.freeze(loading_phase);
        let waiting_phase = status(&mut board, WAITING_COUNTERS);
        assert_eq!(waiting_phase, "waitingDamage");
        for (screen, phase) in [(&frozen, "paused"), (&board, waiting_phase)] {
            let state = live_snapshot(screen, phase, None, 1, str::to_owned);
            assert_eq!(state.group_state, Some("lastObserved"));
            assert_eq!(state.total, Some(600.0));
            assert_eq!(state.round, Some(1));
        }
        assert_eq!(status(&mut board, CAPTURING), "waitingDamage");
        observe(&mut board, &line(2, 1.0, 9.0));
        let next = live_snapshot(
            &board,
            board.live_phase(CAPTURING, true),
            None,
            2,
            str::to_owned,
        );
        assert_eq!(next.group_state, Some("active"));
        assert_eq!((next.round, next.total), (Some(2), Some(9.0)));
    }

    // The collector flushes the row before reporting Capturing. A poll can
    // therefore see that row just after checking stderr and before the status.
    fn check_first_row(statuses: &[&str], row_first: bool) {
        let now = Instant::now();
        let mut board = Board::new(None);
        let mut output = LiveOutput::default();
        board.follow_status(CAPTURING, now);
        observe(&mut board, &line(1, 6.0, 600.0));
        for status in statuses {
            board.follow_status(status, now);
        }
        let last_status = statuses.last().unwrap();
        let waiting = board.live_phase(last_status, true);
        let before = live_snapshot(&board, waiting, None, 1, str::to_owned);
        assert_eq!(
            (before.group_state, before.total),
            (Some("lastObserved"), Some(600.0))
        );

        let mut first: serde_json::Value = serde_json::from_str(&line(2, 1.0, 9.0)).unwrap();
        first["board"] = serde_json::json!({
            "level": "stage", "width": 1, "height": 1,
            "units": [{"key": "char_4169_caledo", "col": 0, "row": 0, "height": 0}]
        });
        if row_first {
            observe(&mut board, &first.to_string());
            output.next(&board, waiting, None, str::to_owned).unwrap();
            assert!(board.placement().is_none());
            board.follow_status(CAPTURING, now);
        } else {
            board.follow_status(CAPTURING, now);
            observe(&mut board, &first.to_string());
        }
        let phase = board.live_phase(CAPTURING, true);
        output.next(&board, phase, None, str::to_owned).unwrap();
        let state = output.last.as_ref().unwrap();
        assert_eq!(
            (state.phase, state.group_state, state.round, state.total),
            ("live", Some("active"), Some(2), Some(9.0))
        );
        assert_eq!(state.board.as_ref().unwrap().units.len(), 1);

        observe(&mut board, &line(2, 2.0, 11.0));
        assert_eq!(
            (board.round_marker(), board.total_damage()),
            (Some(2), 11.0)
        );
    }

    #[test]
    fn first_row_after_loading_survives_either_status_order() {
        for row_first in [false, true] {
            check_first_row(&[LOADING, WAITING_COUNTERS], row_first);
        }
    }

    #[test]
    fn first_row_after_preparation_survives_either_status_order() {
        for row_first in [false, true] {
            check_first_row(&[PREPARING], row_first);
        }
    }

    /// A poll drains statuses before reading the flushed file. Exercise the same
    /// deadline on startup, with A still visible, and with both groups unread.
    fn check_queued_preparation(name: &str, boundary: Option<&str>, read_first: bool) {
        let dir = scratch(name);
        let path = dir.join("1-7.jsonl");
        let mut writer = File::create(&path).unwrap();
        let mut tail = Tail::open(&path).unwrap();
        let now = Instant::now();
        let keep = Duration::from_secs(1);
        let mut board = Board::new(Some(keep));
        let snapshot = |board: &Board, raw| {
            live_snapshot(board, board.live_phase(raw, true), None, 1, str::to_owned)
        };

        writeln!(writer, "{}", line(1, 1.0, 100.0)).unwrap();
        writeln!(writer, "{}", line(1, 6.0, 600.0)).unwrap();
        board.follow_status(CAPTURING, now);
        let (round, total) = if let Some(boundary) = boundary {
            if read_first {
                tail.poll(&mut board).unwrap();
            }
            board.follow_status(boundary, now);
            board.follow_status(WAITING_COUNTERS, now);
            if read_first && boundary == LOADING {
                let state = snapshot(&board, WAITING_COUNTERS);
                assert_eq!(
                    (state.group_state, state.total),
                    (Some("lastObserved"), Some(600.0))
                );
            }
            writeln!(writer, "{}", line(2, 1.0, 9.0)).unwrap();
            writeln!(writer, "{}", line(2, 2.0, 11.0)).unwrap();
            board.follow_status(CAPTURING, now);
            (2, 11.0)
        } else {
            (1, 600.0)
        };

        board.follow_status(PREPARING, now);
        tail.poll(&mut board).unwrap();
        let state = snapshot(&board, PREPARING);
        assert_eq!(
            (state.group_state, state.round, state.total),
            (Some("lastObserved"), Some(round), Some(total))
        );
        assert!(!board.expire(now + keep - Duration::from_millis(1)));
        assert!(board.expire(now + keep));
        board.follow_status(WAITING_COUNTERS, now + keep);
        tail.poll(&mut board).unwrap();
        let state = snapshot(&board, WAITING_COUNTERS);
        assert_eq!(
            (state.phase, state.group_state, state.round, state.total),
            ("waitingDamage", None, None, None)
        );

        // The next first row can arrive before its Capturing status.
        writeln!(writer, "{}", line(round + 1, 1.0, 19.0)).unwrap();
        tail.poll(&mut board).unwrap();
        board.follow_status(CAPTURING, now + keep);
        let state = snapshot(&board, CAPTURING);
        assert_eq!(
            (state.group_state, state.round, state.total),
            (Some("active"), Some(round + 1), Some(19.0))
        );
        drop((writer, tail));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn queued_preparation_expires_the_first_unread_group_before_starting() {
        check_queued_preparation("queued-preparation", None, false);
    }

    #[test]
    fn queued_preparation_expires_b_while_a_was_retained() {
        check_queued_preparation("retained-first", Some(LOADING), true);
    }

    #[test]
    fn queued_preparation_expires_b_when_both_groups_are_unread() {
        for boundary in [LOADING, PREPARING] {
            check_queued_preparation("two-queued", Some(boundary), false);
        }
    }

    #[test]
    fn resuming_the_same_group_cannot_reserve_the_next_early_row() {
        let dir = scratch("same-group-resume");
        let path = dir.join("1-7.jsonl");
        let mut writer = File::create(&path).unwrap();
        let mut tail = Tail::open(&path).unwrap();
        let now = Instant::now();
        let mut board = Board::new(Some(Duration::ZERO));
        writeln!(writer, "{}", line(1, 6.0, 600.0)).unwrap();
        board.follow_status(CAPTURING, now);
        tail.poll(&mut board).unwrap();
        writeln!(writer, "{}", line(1, 7.0, 610.0)).unwrap();
        for status in [LOADING, CAPTURING, PREPARING] {
            board.follow_status(status, now);
        }
        tail.poll(&mut board).unwrap();
        assert_eq!(board.total_damage(), 610.0);
        writeln!(writer, "{}", line(2, 1.0, 9.0)).unwrap();
        tail.poll(&mut board).unwrap();
        assert!(!board.expire(now));
        board.follow_status(CAPTURING, now);
        assert_eq!((board.round_marker(), board.total_damage()), (Some(2), 9.0));
        drop((writer, tail));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn extra_statuses_and_rows_do_not_consume_another_group() {
        let now = Instant::now();
        let mut board = Board::new(Some(Duration::ZERO));
        for status in [
            CAPTURING,
            LOADING,
            WAITING_COUNTERS,
            CAPTURING,
            "No validated frame at this tick; nothing was written.",
            CAPTURING,
            PREPARING,
        ] {
            board.follow_status(status, now);
        }
        for (group, time, damage) in [
            (1, 1.0, 100.0),
            (1, 6.0, 600.0),
            (2, 1.0, 9.0),
            (2, 2.0, 11.0),
            (3, 1.0, 19.0),
        ] {
            observe(&mut board, &line(group, time, damage));
        }
        assert!(!board.expire(now));
        board.follow_status(CAPTURING, now);
        assert_eq!(
            (board.round_marker(), board.total_damage()),
            (Some(3), 19.0)
        );
    }

    #[test]
    fn starting_before_the_first_read_closes_only_the_confirmed_group() {
        let now = Instant::now();
        let mut board = Board::new(None);
        for status in [CAPTURING, PREPARING, WAITING_COUNTERS] {
            board.follow_status(status, now);
        }
        observe(&mut board, &line(1, 6.0, 600.0));
        assert!(board.is_empty());
        observe(&mut board, &line(2, 1.0, 9.0));
        board.follow_status(CAPTURING, now);
        assert_eq!((board.round_marker(), board.total_damage()), (Some(2), 9.0));
    }

    #[test]
    fn late_correction_cannot_claim_the_next_unread_groups_deadline() {
        let now = Instant::now();
        let mut board = Board::new(Some(Duration::ZERO));
        board.follow_status(CAPTURING, now);
        observe(&mut board, &line(1, 6.0, 600.0));
        board.follow_status(PREPARING, now);
        assert!(board.expire(now));
        board.follow_status(CAPTURING, now);
        board.follow_status(PREPARING, now);
        observe(&mut board, &line(1, 6.0, 601.0));
        assert!(board.is_empty());
        observe(&mut board, &line(2, 1.0, 9.0));
        assert_eq!(board.total_damage(), 9.0);
        assert!(board.expire(now));
    }

    #[test]
    fn preparation_without_a_capture_cannot_claim_the_next_first_row() {
        let now = Instant::now();
        let mut board = Board::new(Some(Duration::ZERO));
        board.follow_status(WAITING_COUNTERS, now);
        board.follow_status(PREPARING, now);
        observe(&mut board, &line(1, 1.0, 9.0));
        assert!(!board.expire(now));
        board.follow_status(CAPTURING, now);
        assert_eq!((board.round_marker(), board.total_damage()), (Some(1), 9.0));
    }

    #[test]
    fn preparation_closes_same_group_corrections_even_if_the_first_status_was_late() {
        let now = Instant::now();
        let mut board = Board::new(None);
        observe(&mut board, &line(1, 6.0, 600.0));
        board.follow_status(PREPARING, now);
        observe(&mut board, &line(1, 6.0, 601.0));
        assert_eq!(board.total_damage(), 601.0);
        board.follow_status(CAPTURING, now);
        assert!(board.is_empty());
        observe(&mut board, &line(1, 6.0, 602.0));
        assert!(board.is_empty());
    }

    #[test]
    fn previous_deadline_cannot_expire_an_early_first_row_from_another_stream() {
        let now = Instant::now();
        let keep = Duration::from_secs(1);
        let mut board = Board::new(Some(keep));
        board.follow_status(CAPTURING, now);
        observe(&mut board, &line(1, 6.0, 600.0));
        board.follow_status(PREPARING, now);
        // A new stream can reuse the old marker.
        observe(
            &mut board,
            &line(1, 1.0, 9.0).replace(r#""stream_id":1"#, r#""stream_id":2"#),
        );
        assert!(!board.expire(now + keep));
        board.follow_status(CAPTURING, now + keep);
        assert_eq!((board.round_marker(), board.total_damage()), (Some(2), 9.0));
    }

    #[test]
    fn native_meter_and_heads_hide_live_data_until_counters_resume() {
        use crate::{
            config::{Columns, Config},
            text,
            view::{self, Font, Measure, Op, Picture},
        };
        struct Fixed;
        impl Measure for Fixed {
            fn width(&mut self, text: &str, font: &Font) -> i32 {
                text.chars().count() as i32 * font.px / 2
            }
        }
        let mut widgets = Config::default().widgets;
        widgets.meter.columns = Columns {
            damage: true,
            dps: true,
            hps: true,
            share: false,
        };
        widgets.heads.fields = widgets.meter.columns.clone();
        let check = |picture: Picture, visible: bool| {
            let shown: Vec<_> = picture
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert!(shown.contains(&"600"), "{shown:?}");
            for rate in [text::per_second("100"), text::per_second("25")] {
                assert_eq!(
                    shown.iter().any(|s| s.contains(&rate)),
                    visible,
                    "{shown:?}"
                );
            }
        };
        let mut board = Board::new(None);
        board.follow(Phase::Battle, Instant::now());
        observe(&mut board, &line(1, 1.0, 100.0));
        observe(&mut board, &line(1, 6.0, 600.0));
        board.placement = Some(Placement {
            level: "stage".into(),
            width: 1,
            height: 1,
            units: vec![UnitTile {
                key: "char_4169_caledo".into(),
                col: 0,
                row: 0,
                height: 0,
            }],
        });
        for visible in [true, false] {
            if !visible {
                board.follow_status(WAITING_COUNTERS, Instant::now());
                assert_eq!(board.live_phase(WAITING_COUNTERS, true), "waitingDamage");
            }
            check(
                view::meter(&board, &widgets.meter, 1.0, &mut Fixed),
                visible,
            );
            check(
                view::head(&board.rows()[0], &widgets.heads, 1.0, 1, &mut Fixed).unwrap(),
                visible,
            );
            assert_eq!(board.placement().is_some(), visible);
        }
        board.follow_status(CAPTURING, Instant::now());
        observe(&mut board, &line(1, 7.0, 700.0));
        assert_eq!(board.round_marker(), Some(1));
        assert_eq!(
            (board.recent_dps(), board.recent_hps()),
            (Some(100.0), Some(25.0))
        );
        assert!(board.placement().is_none());
    }

    #[test]
    fn explicit_waiting_for_counters_hides_stale_rates_and_placement() {
        let mut board = Board::new(None);
        board.follow(Phase::Battle, Instant::now());
        observe(&mut board, &line(1, 1.0, 100.0));
        observe(&mut board, &line(1, 6.0, 600.0));
        board.placement = Some(Placement {
            level: "stage".to_string(),
            width: 1,
            height: 1,
            units: vec![],
        });
        board.follow_status(WAITING_COUNTERS, Instant::now());
        let phase = board.live_phase(WAITING_COUNTERS, true);
        assert_eq!(phase, "waitingDamage");
        let state = live_snapshot(&board, phase, None, 1, str::to_owned);
        assert_eq!(state.group_state, Some("active"));
        assert_eq!(state.total, Some(600.0));
        assert!(state.recent_dps.is_none() && state.recent_hps.is_none() && state.board.is_none());
        assert!(state.rows[0].recent_dps.is_none() && state.rows[0].recent_hps.is_none());
        for phase in ["waitingGame", "waitingBattle"] {
            let state = live_snapshot(&board.freeze(phase), "paused", None, 2, str::to_owned);
            assert_eq!(state.group_state, Some("lastObserved"));
        }
    }

    #[test]
    fn live_snapshot_preserves_breakdown_healing_and_clears_rates_when_paused() {
        let mut board = Board::new(None);
        board.follow(Phase::Battle, Instant::now());
        observe(&mut board, &line(2, 1.0, 100.0));
        observe(&mut board, &line(2, 6.0, 600.0));
        let mut output = LiveOutput::default();
        let active = output.next(&board, "live", None, str::to_owned).unwrap();
        assert!(output.next(&board, "live", None, str::to_owned).is_none());
        let json: serde_json::Value =
            serde_json::from_str(active.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(json["phase"], "live");
        assert_eq!(json["revision"], 1);
        assert_eq!(json["round"], 2);
        assert_eq!(json["groupState"], "active");
        assert_eq!(json["total"], 600.0);
        assert_eq!(json["totalHealing"], 150.0);
        assert_eq!(json["recentDps"], 100.0);
        assert_eq!(json["recentHps"], 25.0);
        assert_eq!(json["rows"][0]["physical"], 600.0);
        assert_eq!(json["rows"][0]["healing"], 150.0);

        let waiting = output
            .next(&board, "waitingBattle", None, str::to_owned)
            .unwrap();
        let retained: serde_json::Value =
            serde_json::from_str(waiting.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(retained["revision"], 2);
        assert_eq!(retained["groupState"], "lastObserved");
        assert_eq!(retained["total"], 600.0);
        assert!(retained["recentDps"].is_null());
        assert!(retained["rows"][0]["recentHps"].is_null());

        let frozen = board.freeze("waitingBattle");
        let paused = output.next(&frozen, "paused", None, str::to_owned).unwrap();
        let paused_json: serde_json::Value =
            serde_json::from_str(paused.strip_prefix("live ").unwrap()).unwrap();
        assert_eq!(paused_json["phase"], "paused");
        assert_eq!(paused_json["revision"], 3);
        assert_eq!(paused_json["groupState"], "lastObserved");
        assert_eq!(paused_json["total"], 600.0);
        assert!(paused_json["recentDps"].is_null());
        assert!(paused_json["recentHps"].is_null());
        assert!(paused_json["rows"][0]["recentDps"].is_null());
        assert!(paused_json["rows"][0]["recentHps"].is_null());
    }
}
